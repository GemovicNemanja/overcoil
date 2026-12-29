//! `doctor.report` and `doctor.probe` over the real sockets, as the built-in principal.
//!
//! The agent CLIs are fake executables in the test's temporary directory, found only through a
//! stored profile's `path_prepend`, as a real installation would be. No test calls a real agent
//! CLI or reaches the network. The fake `claude` writes the environment it was started with to a
//! file beside itself, so the test sees exactly what a probe hands a program, and its sign-in
//! output names an account, which must appear nowhere in what the runtime answers.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use overcoil_engine::probe::PROBE_TIMEOUT;
use overcoil_engine::profile::Profile;
use overcoil_engine::recipes::recipes;
use overcoil_protocol::ops::{DoctorProbeResult, DoctorReportResult, Finding, FindingSeverity};
use overcoil_runtime::profiles::definition_digest;
use overcoil_runtime::serve::start;
use overcoil_store::chain::ProfileWrite;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, ProfileDefinition};
use serde_json::{Value, json};
use support::{Client, Temp};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const ACCOUNT: &str = "person@example.com";
    pub const ORGANIZATION: &str = "Example Org Ltd";
    /// A name no session holds, which a profile passes.
    pub const ABSENT: &str = "OVERCOIL_DOCTOR_ABSENT_VARIABLE";

    pub fn store_profile(store: &mut Store, name: &str, profile: &Profile) {
        store
            .append_decision(
                vec![Payload::ProfileDefinition(ProfileDefinition {
                    definition_digest: definition_digest(profile),
                    name: name.to_owned(),
                    revision: 1,
                })],
                &[ProfileWrite {
                    name: name.to_owned(),
                    revision: 1,
                    preset: None,
                    definition_json: serde_json::to_string(profile).unwrap(),
                }],
                None,
                support::NOW_MS,
            )
            .unwrap();
    }

    /// The fake Claude Code: a version and a sign-in state read from files beside it, and the
    /// environment it saw written beside it.
    pub fn install_claude(bin: &Path) {
        let script = format!(
            "#!/bin/sh\n/usr/bin/env > '{dir}/env.txt'\ncase \"$1\" in\n  --version) cat '{dir}/version.txt' ;;\n  auth) cat '{dir}/auth.json' ;;\nesac\necho 'this goes to standard error' >&2\n",
            dir = bin.display()
        );
        let path = bin.join("claude");
        overcoil_fixtures::executable::write(&path, &script, 0o755).unwrap();
        answer(bin, "2.1.273 (Claude Code)\n", true);
    }

    pub fn answer(bin: &Path, version: &str, signed_in: bool) {
        fs::write(bin.join("version.txt"), version).unwrap();
        fs::write(
            bin.join("auth.json"),
            json!({
                "loggedIn": signed_in,
                "authMethod": "claude.ai",
                "email": ACCOUNT,
                "orgName": ORGANIZATION,
            })
            .to_string(),
        )
        .unwrap();
    }

    pub async fn local(temp: &Temp, socket: &Path) -> Client {
        let mut client = Client::connect(socket).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn report(client: &mut Client, checks: Value) -> DoctorReportResult {
        let response = client
            .call("doctor.report", json!({"checks": checks}), None)
            .await;
        assert!(response.ok, "{:?}", response.error);
        serde_json::from_value(Value::Object(response.result.unwrap())).unwrap()
    }

    /// How long a probe's answer may take on any machine: the runtime starts at most one
    /// program per check and recipe, one after another, and stops each at [`PROBE_TIMEOUT`];
    /// [`support::BOUND`] covers the rest of its work. A slow machine makes the programs slow,
    /// never the answer later than this.
    pub fn probe_bound(checks: &Value) -> Duration {
        let programs = checks.as_array().map_or(0, Vec::len) * recipes().unwrap().len();
        PROBE_TIMEOUT * u32::try_from(programs).unwrap() + support::BOUND
    }

    /// The probe's result, and the response's text, which must never name the account.
    pub async fn probe(client: &mut Client, checks: Value) -> (DoctorProbeResult, String) {
        let bound = probe_bound(&checks);
        let response = client
            .call_within("doctor.probe", json!({"checks": checks}), None, bound)
            .await;
        assert!(response.ok, "{:?}", response.error);
        let text = serde_json::to_string(&response).unwrap();
        let result = serde_json::from_value(Value::Object(response.result.unwrap())).unwrap();
        (result, text)
    }

    pub fn for_recipe<'a>(findings: &'a [Finding], recipe: &str) -> &'a Finding {
        findings
            .iter()
            .find(|finding| finding.details.get("recipe") == Some(&json!(recipe)))
            .unwrap_or_else(|| panic!("no finding for {recipe}: {findings:?}"))
    }

    pub fn setup() -> (Temp, PathBuf) {
        let temp = Temp::new();
        let bin = temp.root.parent().unwrap().join("bin");
        fs::create_dir(&bin).unwrap();
        let bin = fs::canonicalize(bin).unwrap();
        install_claude(&bin);
        let empty = temp.root.parent().unwrap().join("empty");
        fs::create_dir(&empty).unwrap();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let mut claude = Profile::empty();
        claude.path_prepend = vec![bin.to_string_lossy().into_owned()];
        claude.pass = vec![ABSENT.to_owned()];
        store_profile(&mut store, "claude-code", &claude);
        let mut codex = Profile::empty();
        codex.path_prepend = vec![
            empty.to_string_lossy().into_owned(),
            "/nonexistent/overcoil/bin".to_owned(),
        ];
        store_profile(&mut store, "codex", &codex);
        drop(store);
        (temp, bin)
    }
}

use helpers::*;

#[tokio::test]
async fn the_report_runs_every_passive_check_and_starts_nothing() {
    let (temp, bin) = setup();
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;

    let full = report(&mut client, Value::Null).await;
    let checks: Vec<&str> = full.findings.iter().map(|f| f.check.as_str()).collect();
    assert_eq!(
        checks,
        [
            "runtime.version",
            "runtime.integrity",
            "runtime.full_disk_access",
            "runtime.queue",
            "runtime.keep_awake",
            "runtime.auto_update",
            "runtime.bash",
            "environment.session_snapshot",
            "environment.profile_paths",
            "environment.command_executables",
            "environment.developer_tools",
        ]
    );
    assert_eq!(
        full.probes_available,
        [
            "runtime.privacy_grants",
            "environment.agent_cli_version",
            "environment.agent_cli_sign_in"
        ]
    );
    assert!(!bin.join("env.txt").exists(), "a report started a program");

    let integrity = &full.findings[1];
    assert_eq!(integrity.severity, FindingSeverity::Ok);
    // The test runtime runs from no installed copy, so it never checks for updates.
    let updates = &full.findings[5];
    assert_eq!(updates.check, "runtime.auto_update");
    assert_eq!(updates.severity, FindingSeverity::Warning);
    // The test runtime has no bundled Bash directory, which the report says without looking
    // further.
    let bash = &full.findings[6];
    assert_eq!(bash.severity, FindingSeverity::Error);
    assert_eq!(bash.details["path"], Value::Null);
    let session = &full.findings[7];
    assert_eq!(session.severity, FindingSeverity::Warning);
    assert_eq!(session.details["started_by"], "foreground");
    assert_eq!(
        session.details["missing"],
        json!([{"profile": "claude-code", "names": [ABSENT]}])
    );
    let paths = &full.findings[8];
    assert_eq!(paths.severity, FindingSeverity::Warning);
    assert_eq!(
        paths.details["missing"],
        json!([{"profile": "codex", "revision": 1, "directories": ["/nonexistent/overcoil/bin"]}])
    );
    assert_eq!(
        paths.next_step.as_ref().unwrap().action,
        "install_executable"
    );
    // No command is approved, so there is no program to look for.
    let executables = &full.findings[9];
    assert_eq!(executables.severity, FindingSeverity::Ok);
    assert_eq!(
        Value::Object(executables.details.clone()),
        json!({"missing": [], "unchecked": []})
    );
    // Whether this machine has the developer tools is its own; the finding says which.
    let developer = &full.findings[10];
    assert_eq!(
        developer.severity == FindingSeverity::Ok,
        developer.details["developer_directory"].is_string()
    );

    // A subset, in the report's own order.
    let some = report(
        &mut client,
        json!(["environment.profile_paths", "runtime.version"]),
    )
    .await;
    let checks: Vec<&str> = some.findings.iter().map(|f| f.check.as_str()).collect();
    assert_eq!(checks, ["runtime.version", "environment.profile_paths"]);

    // A probe and an unknown name are not passive checks.
    let refused = client
        .call(
            "doctor.report",
            json!({"checks": ["environment.agent_cli_version", "no.such.check"]}),
            None,
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(
        error.details["unknown_checks"],
        json!(["environment.agent_cli_version", "no.such.check"])
    );
    let empty = client
        .call("doctor.report", json!({"checks": []}), None)
        .await;
    assert_eq!(empty.error.unwrap().code, "invalid_params");
    assert!(!bin.join("env.txt").exists());
    running.stop().await;
}

#[tokio::test]
async fn a_probe_runs_the_recipe_on_the_profile_path_and_discloses_it() {
    let (temp, bin) = setup();
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;

    let (result, text) = probe(
        &mut client,
        json!([
            "environment.agent_cli_sign_in",
            "environment.agent_cli_version"
        ]),
    )
    .await;
    // Probes in registry order, one finding per recipe whose profile is stored.
    let checks: Vec<(&str, &str)> = result
        .findings
        .iter()
        .map(|f| (f.check.as_str(), f.details["recipe"].as_str().unwrap()))
        .collect();
    assert_eq!(
        checks,
        [
            ("environment.agent_cli_version", "claude-code"),
            ("environment.agent_cli_version", "codex"),
            ("environment.agent_cli_sign_in", "claude-code"),
            ("environment.agent_cli_sign_in", "codex"),
        ]
    );
    let version = &result.findings[0];
    assert_eq!(version.severity, FindingSeverity::Ok, "{version:?}");
    assert_eq!(version.details["installed_version"], "2.1.273");
    assert_eq!(version.details["tested"], true);
    assert_eq!(version.details["newer"], false);
    assert_eq!(
        version.details["executable"],
        bin.join("claude").to_string_lossy().as_ref()
    );
    // Codex is not on its profile's PATH, and nothing searches for it elsewhere.
    let missing = &result.findings[1];
    assert_eq!(missing.severity, FindingSeverity::Error);
    assert_eq!(missing.details["executable"], Value::Null);
    assert_eq!(
        missing.next_step.as_ref().unwrap().action,
        "install_executable"
    );
    let signed_in = &result.findings[2];
    assert_eq!(signed_in.severity, FindingSeverity::Ok, "{signed_in:?}");
    assert_eq!(signed_in.details["signed_in"], true);
    assert_eq!(signed_in.details["method"], "claude.ai");
    // Nothing identifying the account leaves the probe, nor anything from standard error.
    for withheld in [ACCOUNT, ORGANIZATION, "standard error"] {
        assert!(!text.contains(withheld), "{withheld} in {text}");
    }
    // Each probe says what it ran.
    assert_eq!(result.probes.len(), 2);
    for probe in &result.probes {
        assert!(probe.ran);
        assert!(
            probe
                .disclosure
                .contains(&bin.join("claude").display().to_string()),
            "{}",
            probe.disclosure
        );
    }

    // The program saw the baseline and its profile's PATH, and nothing of the runtime's own
    // environment; its TMPDIR was private and is gone.
    let env = fs::read_to_string(bin.join("env.txt")).unwrap();
    let names: Vec<&str> = env
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name))
        .filter(|name| !["PWD", "OLDPWD", "SHLVL", "_"].contains(name))
        .collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(
        sorted,
        ["HOME", "LANG", "LOGNAME", "PATH", "TMPDIR", "USER"]
    );
    let path = env
        .lines()
        .find_map(|line| line.strip_prefix("PATH="))
        .unwrap();
    assert!(path.starts_with(&format!("{}:", bin.display())), "{path}");
    let tmpdir = env
        .lines()
        .find_map(|line| line.strip_prefix("TMPDIR="))
        .unwrap();
    assert!(tmpdir.contains("/run/probe-"), "{tmpdir}");
    assert!(!Path::new(tmpdir).exists());
    running.stop().await;
}

/// A probe never starts a program inside a command's bundle whose signature doesn't cover it, such as
/// one an earlier release left, which Gatekeeper judges damaged (decisions 0056 and 0065): not a link to it, and not a script whose `#!` line names it.
#[tokio::test]
async fn a_program_inside_a_commands_bundle_is_never_probed_while_no_signature_seals_it() {
    let (temp, bin) = setup();
    let ran = format!(
        "#!/bin/sh\n/usr/bin/env > '{}/env.txt'\necho 2.1.273\n",
        bin.display()
    );
    let left = temp
        .support
        .join("bash/commands/4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d.app/Contents/MacOS/bash");
    fs::create_dir_all(left.parent().unwrap()).unwrap();
    overcoil_fixtures::executable::write(&left, &ran, 0o755).unwrap();
    let bash_dir = temp.root.parent().unwrap().join("refused-bundle-bash");
    fs::create_dir_all(&bash_dir).unwrap();
    overcoil_fixtures::executable::write(&bash_dir.join("bash"), "#!/bin/sh\n", 0o755).unwrap();
    let fake = support::FakeUnapproved::new();
    let mut config = temp.config();
    config.bash_dir = Some(bash_dir);
    config.unapproved = Some(fake as std::sync::Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let claude = bin.join("claude");
    let by_left = format!("#!{}\necho 2.1.273\n", left.display());
    for place in ["script", "link"] {
        fs::remove_file(&claude).unwrap();
        match place {
            "script" => overcoil_fixtures::executable::write(&claude, &by_left, 0o755).unwrap(),
            _ => std::os::unix::fs::symlink(&left, &claude).unwrap(),
        }
        let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
        let version = for_recipe(&result.findings, "claude-code");
        assert_eq!(
            version.severity,
            FindingSeverity::Warning,
            "{place}: {version:?}"
        );
        let reason = version.details["reason"].as_str().unwrap();
        assert!(reason.contains("own bundle"), "{place}: {reason}");
        assert!(!result.probes[0].ran, "{place}");
        assert!(!bin.join("env.txt").exists(), "{place}: nothing started");
    }
    running.stop().await;
}

/// A program started disclaimed from inside Overcoil's bundle would still be judged as Overcoil
/// (decision 0025), so a probe never starts one: not a script whose `#!` line names the bundled
/// Bash, and not a link to a program in the bundle. The fake platform counts a bundle named
/// after Overcoil as its own.
#[tokio::test]
async fn a_program_that_would_start_from_inside_overcoil_is_never_probed() {
    let (temp, bin) = setup();
    let bundle = bin.join("Overcoil.app/Contents");
    // Either would write the environment it saw beside the fake, as the fake does, if it ran.
    let ran = format!(
        "#!/bin/sh\n/usr/bin/env > '{}/env.txt'\necho 2.1.273\n",
        bin.display()
    );
    let bash = bundle.join("Resources/bash/bash");
    let tool = bundle.join("MacOS/claude");
    for program in [&bash, &tool] {
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        overcoil_fixtures::executable::write(program, &ran, 0o755).unwrap();
    }
    let mut config = temp.config();
    config.unapproved = Some(support::FakeUnapproved::new()
        as std::sync::Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let claude = bin.join("claude");
    let by_bash = format!("#!{}\necho 2.1.273\n", bash.display());
    for place in ["script", "link"] {
        fs::remove_file(&claude).unwrap();
        match place {
            "script" => overcoil_fixtures::executable::write(&claude, &by_bash, 0o755).unwrap(),
            _ => std::os::unix::fs::symlink(&tool, &claude).unwrap(),
        }
        let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
        let version = for_recipe(&result.findings, "claude-code");
        assert_eq!(
            version.severity,
            FindingSeverity::Warning,
            "{place}: {version:?}"
        );
        let reason = version.details["reason"].as_str().unwrap();
        assert!(reason.contains("inside Overcoil"), "{place}: {reason}");
        assert_eq!(result.probes.len(), 1);
        assert!(!result.probes[0].ran, "{place}");
        assert!(!bin.join("env.txt").exists(), "{place}: nothing started");
    }
    // A program outside every bundle is probed as before.
    fs::remove_file(&claude).unwrap();
    install_claude(&bin);
    let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
    let version = for_recipe(&result.findings, "claude-code");
    assert_eq!(version.severity, FindingSeverity::Ok, "{version:?}");
    assert!(result.probes[0].ran);
    running.stop().await;
}

/// `runtime.privacy_grants` over the fake platform's preflight (decision 0028): it asks from
/// the shared copy and each command's bundle, started as a run without approval starts, with the
/// baseline environment and no profile's; a grant is a warning naming the program, its command
/// and the services granted, refusals and undecided services are no grant, and a program whose
/// probe can't answer makes the finding say it can't tell. Nothing is written to a privacy
/// record: the platform here is the fake's.
#[tokio::test]
async fn the_privacy_probe_names_each_grant_a_program_runs_without_approval_start_from_holds() {
    use overcoil_runtime::privacy::Answer;
    use overcoil_runtime::unapproved::{Platform, Starter};
    use std::collections::BTreeMap;
    use std::sync::Arc;

    const FIRST: &str = "0b1c2d3e-4f50-4612-8734-956a7b8c9d0e";
    const SECOND: &str = "1f2e3d4c-5b6a-4798-8a9b-0c1d2e3f4a5b";
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let bash_dir = temp
        .root
        .parent()
        .unwrap()
        .join("Overcoil.app/Contents/Resources/bash");
    fs::create_dir_all(&bash_dir).unwrap();
    overcoil_fixtures::executable::write(&bash_dir.join("bash"), "#!/bin/sh\n", 0o755).unwrap();
    let fake = support::FakeUnapproved::new();
    // The bundles two commands' first runs without approval made.
    let starter = Starter::new(
        Arc::clone(&fake) as Arc<dyn Platform>,
        &temp.support,
        Some(&bash_dir),
    );
    let first = starter.command_bash(FIRST, "first-command").unwrap();
    let second = starter.command_bash(SECOND, "second-command").unwrap();
    drop(starter);
    let mut config = temp.config();
    config.bash_dir = Some(bash_dir);
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn Platform>);
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let copy = temp.support.join("bash/bash");
    let commands = temp.support.join("bash/commands");
    let checks = json!(["runtime.privacy_grants"]);

    // Nothing granted anywhere: every service undecided, or refused.
    fake.answers.lock().unwrap().insert(
        first.clone(),
        Some(
            overcoil_runtime::privacy::SERVICES
                .iter()
                .map(|service| (service.name, Answer::Refused))
                .collect(),
        ),
    );
    let (result, _) = probe(&mut client, checks.clone()).await;
    assert_eq!(result.findings.len(), 1);
    let found = &result.findings[0];
    assert_eq!(found.check, "runtime.privacy_grants");
    assert_eq!(found.severity, FindingSeverity::Ok, "{found:?}");
    assert_eq!(found.details["grants"], json!([]));
    assert_eq!(result.probes.len(), 1);
    assert!(result.probes[0].ran);
    assert!(
        result.probes[0]
            .disclosure
            .starts_with("Started 3 programs"),
        "{}",
        result.probes[0].disclosure
    );
    let preflighted = fake.preflighted.lock().unwrap().clone();
    assert_eq!(
        preflighted
            .iter()
            .map(|(program, _)| program.clone())
            .collect::<Vec<_>>(),
        [copy.clone(), first.clone(), second.clone()]
    );
    let env = &preflighted[0].1;
    let names: Vec<&str> = env.keys().map(String::as_str).collect();
    assert_eq!(names, ["HOME", "LANG", "LOGNAME", "PATH", "TMPDIR", "USER"]);

    // A grant to the shared copy is named with no command; one to a command's bundle with it.
    let granted = |services: &[&'static str]| -> Option<BTreeMap<&'static str, Answer>> {
        Some(
            services
                .iter()
                .map(|name| (*name, Answer::Granted))
                .collect(),
        )
    };
    fake.answers
        .lock()
        .unwrap()
        .insert(copy.clone(), granted(&["full_disk_access", "documents"]));
    fake.answers
        .lock()
        .unwrap()
        .insert(second.clone(), granted(&["screen_recording"]));
    let (result, text) = probe(&mut client, checks.clone()).await;
    let found = &result.findings[0];
    assert_eq!(found.severity, FindingSeverity::Warning, "{found:?}");
    assert_eq!(found.details.get("reason"), None);
    assert_eq!(
        found.details["grants"],
        json!([
            {"path": copy, "command_id": null, "services": ["full_disk_access", "documents"]},
            {"path": commands.join(format!("{SECOND}.app")), "command_id": SECOND,
                "services": ["screen_recording"]},
        ])
    );
    assert!(found.summary.starts_with("2 programs"), "{}", found.summary);
    for claim in ["safe", "limited", "sandbox"] {
        assert!(!text.contains(claim), "{claim}: {text}");
    }

    // A program whose probe can't answer: the finding can't tell, and still names what it found.
    fake.answers.lock().unwrap().insert(first.clone(), None);
    let (result, _) = probe(&mut client, checks.clone()).await;
    let found = &result.findings[0];
    assert_eq!(found.severity, FindingSeverity::Warning, "{found:?}");
    assert_eq!(found.details["reason"], "cannot_tell");
    assert_eq!(found.details["grants"].as_array().unwrap().len(), 2);
    assert!(result.probes[0].ran);
    running.stop().await;

    // A runtime that can't start a run without approval asks nothing, and can't tell.
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let asked = fake.preflighted.lock().unwrap().len();
    let (result, _) = probe(&mut client, checks).await;
    let found = &result.findings[0];
    assert_eq!(found.severity, FindingSeverity::Warning, "{found:?}");
    assert_eq!(found.details["reason"], "cannot_tell");
    assert!(!result.probes[0].ran);
    assert_eq!(fake.preflighted.lock().unwrap().len(), asked);
    running.stop().await;
}

#[tokio::test]
async fn an_untested_version_warns_and_a_signed_out_cli_is_an_error() {
    let (temp, bin) = setup();
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;

    answer(&bin, "9.9.9 (Claude Code)\n", false);
    let (result, text) = probe(
        &mut client,
        json!([
            "environment.agent_cli_version",
            "environment.agent_cli_sign_in"
        ]),
    )
    .await;
    let version = for_recipe(&result.findings[..2], "claude-code");
    assert_eq!(version.severity, FindingSeverity::Warning);
    assert_eq!(version.details["installed_version"], "9.9.9");
    assert_eq!(version.details["tested"], false);
    // A version past every tested one is said to be newer, as a self-updating CLI usually is.
    assert_eq!(version.details["newer"], true);
    assert!(
        version.summary.contains("newer than every version"),
        "{version:?}"
    );
    let signed_out = for_recipe(&result.findings[2..], "claude-code");
    assert_eq!(signed_out.severity, FindingSeverity::Error);
    assert_eq!(signed_out.details["signed_in"], false);
    assert_eq!(signed_out.details["method"], Value::Null);
    assert!(!text.contains(ACCOUNT));

    // Output the recipe can't read is a warning with the reason, never a guess.
    answer(&bin, "claude version nine\n", true);
    fs::write(bin.join("auth.json"), "Signed in as someone\n").unwrap();
    let (result, text) = probe(
        &mut client,
        json!([
            "environment.agent_cli_version",
            "environment.agent_cli_sign_in"
        ]),
    )
    .await;
    for finding in [
        for_recipe(&result.findings[..2], "claude-code"),
        for_recipe(&result.findings[2..], "claude-code"),
    ] {
        assert_eq!(finding.severity, FindingSeverity::Warning, "{finding:?}");
        assert!(finding.details["reason"].is_string());
    }
    assert!(!text.contains("someone"));

    // A passive check is not a probe.
    let refused = client
        .call("doctor.probe", json!({"checks": ["runtime.queue"]}), None)
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(error.details["unknown_checks"], json!(["runtime.queue"]));
    running.stop().await;
}

/// Two recipes that share one program, a recipe and its variant, are each probed through their
/// own stored profile, and each judges the one installed version against its own
/// `tested_versions`.
#[tokio::test]
async fn recipes_that_share_a_program_each_judge_its_version() {
    let (temp, bin) = setup();
    {
        let mut store = temp.open_store();
        let mut repo = Profile::empty();
        repo.path_prepend = vec![bin.to_string_lossy().into_owned()];
        store_profile(&mut store, "claude-code-repo", &repo);
    }
    let base = overcoil_engine::recipes::recipe("claude-code")
        .unwrap()
        .unwrap();
    let variant = overcoil_engine::recipes::recipe("claude-code-repo")
        .unwrap()
        .unwrap();
    assert_eq!(base.executable, variant.executable);
    // A version only one of the two was demonstrated against.
    let only_base = base
        .tested_versions
        .iter()
        .find(|version| !variant.tested_versions.contains(version))
        .expect("one recipe has a version the other hasn't");
    answer(&bin, &format!("{only_base} (Claude Code)\n"), true);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;

    let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
    let recipes: Vec<&str> = result
        .findings
        .iter()
        .map(|finding| finding.details["recipe"].as_str().unwrap())
        .collect();
    assert_eq!(recipes, ["claude-code", "claude-code-repo", "codex"]);
    let (read_only, repository) = (
        for_recipe(&result.findings, "claude-code"),
        for_recipe(&result.findings, "claude-code-repo"),
    );
    for (finding, tested) in [
        (read_only, &base.tested_versions),
        (repository, &variant.tested_versions),
    ] {
        assert_eq!(finding.details["installed_version"], json!(only_base));
        assert_eq!(finding.details["tested_versions"], json!(tested));
        assert_eq!(
            finding.details["executable"],
            bin.join("claude").to_string_lossy().as_ref()
        );
    }
    assert_eq!(read_only.severity, FindingSeverity::Ok, "{read_only:?}");
    assert_eq!(read_only.details["tested"], true);
    assert_eq!(read_only.details["profile"], "claude-code");
    assert_eq!(repository.severity, FindingSeverity::Warning);
    assert_eq!(repository.details["tested"], false);
    // Older than the variant's tested versions, so not newer.
    assert_eq!(repository.details["newer"], false);
    assert_eq!(repository.details["profile"], "claude-code-repo");
    running.stop().await;
}

#[tokio::test]
async fn with_no_recipe_profile_stored_a_probe_runs_nothing() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
    assert_eq!(result.findings.len(), 1);
    assert_eq!(result.findings[0].severity, FindingSeverity::Ok);
    assert_eq!(result.probes.len(), 1);
    assert!(!result.probes[0].ran);
    running.stop().await;
}

/// Without Full Disk Access, `doctor` never looks inside a protected location: a profile's
/// `PATH` directory there is listed as unchecked rather than missing, and a probe whose search
/// reaches it runs nothing and names the location. With the grant, the same directory is looked
/// at like any other. The directory is on a volume that is not mounted, so nothing would be
/// read even with the grant.
#[tokio::test]
async fn doctor_leaves_protected_path_directories_unread_without_the_grant() {
    let volume_bin = format!(
        "/Volumes/OvercoilTestNoSuchVolume{}/bin",
        std::process::id()
    );
    for granted in [false, true] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let mut codex = Profile::empty();
        codex.path_prepend = vec![volume_bin.clone()];
        store_profile(&mut store, "codex", &codex);
        drop(store);
        let mut config = temp.config();
        if granted {
            config.access =
                support::FakeAccess::answering(overcoil_protocol::ops::FullDiskAccess::Granted);
        }
        let running = start(config).await.unwrap();
        let mut client = local(&temp, &running.protocol_socket()).await;

        let paths = &report(&mut client, json!(["environment.profile_paths"]))
            .await
            .findings[0];
        assert_eq!(paths.severity, FindingSeverity::Warning);
        let listed = json!([{"profile": "codex", "revision": 1, "directories": [volume_bin]}]);
        if granted {
            assert_eq!(paths.details["missing"], listed);
            assert_eq!(paths.details["unchecked"], json!([]));
        } else {
            assert_eq!(paths.details["missing"], json!([]));
            assert_eq!(paths.details["unchecked"], listed);
            assert_eq!(
                paths.next_step.as_ref().unwrap().action,
                "grant_full_disk_access"
            );
        }

        let (result, _) = probe(&mut client, json!(["environment.agent_cli_version"])).await;
        let codex = for_recipe(&result.findings, "codex");
        assert_eq!(codex.severity, FindingSeverity::Error);
        assert_eq!(codex.details["executable"], Value::Null);
        if granted {
            assert_eq!(
                codex.next_step.as_ref().unwrap().action,
                "install_executable"
            );
        } else {
            assert_eq!(codex.details["location"], "volumes");
            assert_eq!(
                codex.next_step.as_ref().unwrap().action,
                "grant_full_disk_access"
            );
        }
        assert!(result.probes.iter().all(|probe| !probe.ran));
        running.stop().await;
    }
}

#[cfg(test)]
mod executables {
    use super::*;
    use overcoil_format::Document;
    use overcoil_store::policy::{Admission, Policy, ProfileUse};

    /// A command file running `argv`, listing `profiles`.
    pub fn command(id: &str, name: &str, argv: &str, profiles: &[&str]) -> String {
        format!(
            "---\novercoil: 1\nid: \"{id}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /\nprofiles: [{}]\n---\n\n## Run\n\n```argv\n{argv}\n```\n",
            profiles.join(", ")
        )
    }

    /// A version 2 command file running `block` under `runner`, listing `profiles`, with the
    /// other `members` given as YAML lines.
    pub fn version_2(
        id: &str,
        name: &str,
        members: &str,
        runner: &str,
        block: &str,
        profiles: &[&str],
    ) -> String {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: {name}\nrisk: low\ncwd: /\nprofiles: [{}]\n{members}---\n\n## Run\n\n```{runner}\n{block}\n```\n",
            profiles.join(", ")
        )
    }

    /// Approves `text`, of either format version, at generation 1, granting each profile at
    /// revision 1.
    pub fn approve(temp: &Temp, store: &mut Store, path: &str, text: &str, profiles: &[&str]) {
        let parsed = overcoil_format::parse_document(text.as_bytes());
        assert!(parsed.is_valid(), "{:?}", parsed.diagnostics);
        let document = parsed.document.unwrap();
        let command_id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id,
                    executable_digest: document.executable_digest(),
                    full_file_revision: overcoil_format::full_file_revision(text.as_bytes()),
                    generation: 1,
                    policy: Policy::Confirm,
                    profiles: profiles
                        .iter()
                        .map(|name| ProfileUse {
                            name: (*name).to_owned(),
                            revision: 1,
                        })
                        .collect(),
                    root: temp.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope: None,
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: path.to_owned(),
                    },
                    target: None,
                    examples: None,
                    flow: None,
                }),
                support::NOW_MS,
            )
            .unwrap();
    }
}

#[tokio::test]
async fn approved_commands_whose_program_their_path_misses_are_named() {
    let volume_tool = format!(
        "/Volumes/OvercoilTestNoSuchVolume{}/bin/tool",
        std::process::id()
    );
    for granted in [false, true] {
        let (temp, bin) = setup();
        let found = executables::command(
            "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a01",
            "finds-claude",
            r#"["claude", "--version"]"#,
            &["claude-code"],
        );
        let lost = executables::command(
            "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a02",
            "lost-tool",
            r#"["overcoil-doctor-no-such-tool"]"#,
            &["codex"],
        );
        let unapproved = executables::command(
            "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a03",
            "unapproved-tool",
            r#"["overcoil-doctor-no-such-tool"]"#,
            &[],
        );
        let far = executables::command(
            "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a04",
            "far-tool",
            &format!(r#"["{volume_tool}"]"#),
            &[],
        );
        let mut store = temp.open_store();
        for (name, text, profiles) in [
            ("finds-claude", &found, Some(&["claude-code"][..])),
            ("lost-tool", &lost, Some(&["codex"][..])),
            ("unapproved-tool", &unapproved, None),
            ("far-tool", &far, Some(&[][..])),
        ] {
            temp.write_command(name, text.as_bytes());
            if let Some(profiles) = profiles {
                executables::approve(&temp, &mut store, &format!("{name}.md"), text, profiles);
            }
        }
        drop(store);
        let mut config = temp.config();
        if granted {
            config.access =
                support::FakeAccess::answering(overcoil_protocol::ops::FullDiskAccess::Granted);
        }
        let running = start(config).await.unwrap();
        let mut client = local(&temp, &running.protocol_socket()).await;

        let finding = &report(&mut client, json!(["environment.command_executables"]))
            .await
            .findings[0];
        assert_eq!(finding.severity, FindingSeverity::Error);
        assert_eq!(
            finding.next_step.as_ref().unwrap().action,
            "install_executable"
        );
        let lost_entry = json!({
            "command_id": "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a02",
            "name": "lost-tool",
            "program": "overcoil-doctor-no-such-tool",
            "profiles": ["codex"],
        });
        if granted {
            let far_entry = json!({
                "command_id": "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a04",
                "name": "far-tool",
                "program": volume_tool,
                "profiles": [],
            });
            assert_eq!(finding.details["missing"], json!([far_entry, lost_entry]));
            assert_eq!(finding.details["unchecked"], json!([]));
        } else {
            assert_eq!(finding.details["missing"], json!([lost_entry]));
            assert_eq!(
                finding.details["unchecked"],
                json!([{
                    "command_id": "5d0c6e2a-1f3b-4c8d-9e7a-2b6f4d8c1a04",
                    "name": "far-tool",
                    "program": volume_tool,
                    "location": "volumes",
                }])
            );
        }
        assert!(!bin.join("env.txt").exists(), "a report started a program");
        running.stop().await;
    }
}

#[tokio::test]
async fn version_2_work_commands_and_services_have_their_argv_programs_resolved() {
    let (temp, bin) = setup();
    let ready = "lifetime: service\ntimeout_seconds: 600\nready:\n  type: object\n";
    let files = [
        executables::version_2(
            "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b01",
            "work-finds-claude",
            "",
            "argv",
            r#"["claude", "--version"]"#,
            &["claude-code"],
        ),
        executables::version_2(
            "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b02",
            "work-lost-tool",
            "",
            "argv",
            r#"["overcoil-doctor-no-such-tool", "--check"]"#,
            &["codex"],
        ),
        executables::version_2(
            "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b03",
            "service-lost-tool",
            ready,
            "argv",
            r#"["overcoil-doctor-no-such-server"]"#,
            &["codex"],
        ),
        executables::version_2(
            "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b04",
            "service-finds-claude",
            ready,
            "argv",
            r#"["claude"]"#,
            &["claude-code"],
        ),
        executables::version_2(
            "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b05",
            "bash-lost-tool",
            "",
            "bash",
            "overcoil-doctor-no-such-tool --check",
            &["codex"],
        ),
    ];
    let mut store = temp.open_store();
    for text in &files {
        let name = text.lines().nth(3).unwrap().trim_start_matches("name: ");
        temp.write_command(name, text.as_bytes());
        let profiles: &[&str] = if text.contains("[codex]") {
            &["codex"]
        } else {
            &["claude-code"]
        };
        executables::approve(&temp, &mut store, &format!("{name}.md"), text, profiles);
    }
    // A flow runs no process of its own: its step's program is the work command's to report.
    let flow = "---\novercoil: 2\nid: \"6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b06\"\nname: flow-of-lost-tool\ntitle: flow-of-lost-tool\nrisk: low\ntimeout_seconds: 60\n---\n\n## Run\n\n```flow\nsteps:\n  - id: lost\n    command: {id: \"6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b02\"}\n```\n";
    temp.write_command("flow-of-lost-tool", flow.as_bytes());
    executables::approve(&temp, &mut store, "flow-of-lost-tool.md", flow, &[]);
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running.protocol_socket()).await;
    let shown = client
        .call(
            "command.show",
            json!({"command": "flow-of-lost-tool"}),
            None,
        )
        .await;
    assert!(shown.ok, "{:?}", shown.error);
    assert_eq!(shown.result.unwrap()["review_state"], "approved");

    let finding = &report(&mut client, json!(["environment.command_executables"]))
        .await
        .findings[0];
    assert_eq!(finding.severity, FindingSeverity::Error);
    assert_eq!(
        finding.details["missing"],
        json!([
            {
                "command_id": "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b03",
                "name": "service-lost-tool",
                "program": "overcoil-doctor-no-such-server",
                "profiles": ["codex"],
            },
            {
                "command_id": "6e1d7f3b-2a4c-4d9e-8f1b-3c7a5e9d2b02",
                "name": "work-lost-tool",
                "program": "overcoil-doctor-no-such-tool",
                "profiles": ["codex"],
            },
        ])
    );
    assert_eq!(finding.details["unchecked"], json!([]));
    assert!(!bin.join("env.txt").exists(), "a report started a program");
    running.stop().await;
}

#[tokio::test]
async fn the_bundled_bash_is_looked_at_and_never_started() {
    let (temp, _) = setup();
    let dir = temp.root.parent().unwrap().join("bash-dir");
    fs::create_dir(&dir).unwrap();
    let marker = dir.join("started");
    let bash = dir.join("bash");
    fs::write(&bash, format!("#!/bin/sh\ntouch '{}'\n", marker.display())).unwrap();
    for (mode, severity) in [
        (0o644, FindingSeverity::Error),
        (0o755, FindingSeverity::Ok),
    ] {
        fs::set_permissions(&bash, fs::Permissions::from_mode(mode)).unwrap();
        let mut config = temp.config();
        config.bash_dir = Some(dir.clone());
        let running = start(config).await.unwrap();
        let mut client = local(&temp, &running.protocol_socket()).await;
        let finding = &report(&mut client, json!(["runtime.bash"])).await.findings[0];
        assert_eq!(finding.severity, severity, "mode {mode:o}");
        assert_eq!(finding.details["path"], json!(bash.to_string_lossy()));
        running.stop().await;
    }
    assert!(!marker.exists(), "the report started the bundled Bash");
}

/// The real disclaimed spawn on this Mac. Nothing reads a protected location, so the privacy
/// checks are never reached; that a disclaimed probe can't read through Overcoil's grant is the
/// release walk's `doctor-probe-disclaimed` run.
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use overcoil_runtime::platform::responsible_pid;
    use std::time::Instant;

    #[cfg(test)]
    mod looking {
        use super::*;

        /// Shell lines that write this process's ID to `<name>.pid` in `dir` and wait, at most 4
        /// seconds, for `go-<name>` there.
        pub fn waiting(dir: &Path, name: &str) -> String {
            format!(
                "echo $$ > '{dir}/{name}.tmp' && /bin/mv '{dir}/{name}.tmp' '{dir}/{name}.pid'\ni=0; while [ ! -e '{dir}/go-{name}' ] && [ $i -lt 200 ]; do /bin/sleep 0.02; i=$((i+1)); done\n",
                dir = dir.display()
            )
        }

        /// The process ID a program wrote to `<name>.pid`, once it has.
        pub async fn reported(dir: &Path, name: &str) -> u32 {
            let deadline = Instant::now() + support::BOUND;
            loop {
                if let Ok(text) = fs::read_to_string(dir.join(format!("{name}.pid"))) {
                    return text.trim().parse().unwrap();
                }
                assert!(Instant::now() < deadline, "{name} never reported");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }

    use looking::*;

    #[tokio::test]
    #[ignore = "starts a probe with the disclaimed spawn; make test-macos runs it"]
    async fn a_probe_and_what_it_starts_are_their_own_responsible_processes() {
        let (temp, bin) = setup();
        // The program the profile's PATH names, which starts one of its own, then answers.
        let started = bin.join("started");
        overcoil_fixtures::executable::write(
            &started,
            &format!("#!/bin/sh\n{}", waiting(&bin, "child")),
            0o755,
        )
        .unwrap();
        overcoil_fixtures::executable::write(
            &bin.join("claude"),
            &format!(
                "#!/bin/sh\n'{started}' &\n{}wait\n/bin/cat '{dir}/version.txt'\n",
                waiting(&bin, "claude"),
                started = started.display(),
                dir = bin.display()
            ),
            0o755,
        )
        .unwrap();
        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running.protocol_socket()).await;
        let probing = tokio::spawn(async move {
            probe(&mut client, json!(["environment.agent_cli_version"]))
                .await
                .0
        });
        let probe = reported(&bin, "claude").await;
        let child = reported(&bin, "child").await;
        assert_ne!(probe, std::process::id());
        assert_eq!(
            responsible_pid(probe),
            Some(probe),
            "the probe is its own responsible process, never the runtime's"
        );
        assert_eq!(
            responsible_pid(child),
            Some(probe),
            "what the probe starts is the probe's"
        );
        for name in ["claude", "child"] {
            fs::write(bin.join(format!("go-{name}")), "").unwrap();
        }
        let result = probing.await.unwrap();
        let version = for_recipe(&result.findings, "claude-code");
        assert_eq!(
            version.details["installed_version"], "2.1.273",
            "{version:?}"
        );
    }
}
