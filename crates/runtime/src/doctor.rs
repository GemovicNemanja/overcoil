//! `doctor.report` and `doctor.probe` (`spec/protocol/operations.md`), with the runtime checks
//! the `protocol` area names and the checks and probes of `spec/environment/checks.md`.
//!
//! The report is passive: it reads what the runtime and the store already hold and the file
//! system's view of a profile's directories, and starts nothing. A probe starts an agent CLI,
//! so it runs only when a caller asks for it by name, and each reports what it ran. A probe's
//! output is reduced by the engine to a version, or to whether the CLI is signed in and by which
//! method, before anything here sees it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_engine::argv::{Protected, find_executable};
use overcoil_engine::bash;
use overcoil_engine::environment::{self, Granted, Grants, LANG, Layers};
use overcoil_engine::probe::{self, ProbeError, Probed};
use overcoil_engine::process::Invocation;
use overcoil_engine::profile::{self, Profile};
use overcoil_engine::recipes::{self, CheckKind, Recipe};
use overcoil_format::{ArgvElement, Runner};
use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::ops::{
    DoctorProbeParams, DoctorProbeResult, DoctorReportParams, DoctorReportResult, Finding,
    FindingSeverity, FullDiskAccess, Probe,
};
use overcoil_store::instant::to_time;

use crate::chain::ChainView;
use crate::error;
use crate::negotiation::RUNTIME_VERSIONS;
use crate::ops::{Answer, Caller, answer, internal, parse_params, to_map};
use crate::platform;
use crate::profiles;
use crate::server::Shared;
use crate::unapproved::Program;

/// The runtime checks `operations.md` names that the runtime evaluates, in its order. The
/// connection and the credential are the client's to evaluate.
pub const RUNTIME_CHECKS: [&str; 7] = [
    "runtime.version",
    "runtime.integrity",
    "runtime.full_disk_access",
    "runtime.queue",
    "runtime.keep_awake",
    AUTO_UPDATE_CHECK,
    "runtime.bash",
];

const AUTO_UPDATE_CHECK: &str = "runtime.auto_update";

/// The runtime probes `operations.md` names, in its order; `doctor.probe` accepts them before
/// the other areas' probes.
pub const RUNTIME_PROBES: [&str; 1] = [PRIVACY_CHECK];

const PRIVACY_CHECK: &str = "runtime.privacy_grants";

const VERSION_CHECK: &str = "environment.agent_cli_version";
const SIGN_IN_CHECK: &str = "environment.agent_cli_sign_in";
const SESSION_CHECK: &str = "environment.session_snapshot";
const PATHS_CHECK: &str = "environment.profile_paths";
const EXECUTABLES_CHECK: &str = "environment.command_executables";
const DEVELOPER_CHECK: &str = "environment.developer_tools";

/// The link `xcode-select --switch` writes, naming the selected developer directory.
const XCODE_SELECT_LINK: &str = "var/db/xcode_select_link";

/// The developer directories used when the link is absent, in order.
const DEFAULT_DEVELOPER_DIRECTORIES: [&str; 2] = [
    "Applications/Xcode.app/Contents/Developer",
    "Library/Developer/CommandLineTools",
];

/// How the runtime was started, which decides the login-session snapshot a profile's `pass`
/// copies from (`spec/environment/baseline.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartedBy {
    /// launchd started it, so the snapshot is the launchd user session's.
    Launchd,
    /// Something else started it, such as `overcoil serve` in a terminal, whose environment is
    /// the snapshot.
    Foreground,
}

impl StartedBy {
    /// The runtime's own start: launchd is process 1, and a job it starts is its child.
    pub fn of_this_process() -> Self {
        Self::with_parent(std::os::unix::process::parent_id())
    }

    /// How a runtime whose parent is the process `parent` was started: launchd is process 1.
    pub fn with_parent(parent: u32) -> Self {
        if parent == 1 {
            Self::Launchd
        } else {
            Self::Foreground
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Launchd => "launchd",
            Self::Foreground => "foreground",
        }
    }
}

fn registry_error(error: impl std::fmt::Display) -> Box<ProtocolError> {
    internal(error.to_string())
}

/// The passive checks, runtime ones first, then this area's in registry order.
fn passive_checks() -> Result<Vec<String>, Box<ProtocolError>> {
    let checks = recipes::checks().map_err(registry_error)?;
    Ok(RUNTIME_CHECKS
        .iter()
        .map(|check| (*check).to_owned())
        .chain(
            checks
                .doctor
                .iter()
                .filter(|entry| entry.kind == CheckKind::Passive)
                .map(|entry| entry.check.clone()),
        )
        .collect())
}

/// The probes `doctor.probe` accepts: the runtime's, then this area's in registry order.
fn probe_checks() -> Result<Vec<String>, Box<ProtocolError>> {
    let checks = recipes::checks().map_err(registry_error)?;
    Ok(RUNTIME_PROBES
        .iter()
        .map(|check| (*check).to_owned())
        .chain(
            checks
                .doctor
                .iter()
                .filter(|entry| entry.kind == CheckKind::Probe)
                .map(|entry| entry.check.clone()),
        )
        .collect())
}

fn unknown_checks(unknown: &[String], message: &str) -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        message,
        Some("/params/checks"),
        json!({"unknown_checks": unknown}),
    )
}

fn finding(
    check: &str,
    severity: FindingSeverity,
    summary: impl Into<String>,
    details: Value,
    next_step: Option<NextStep>,
) -> Finding {
    Finding {
        check: check.to_owned(),
        severity,
        summary: summary.into(),
        details: match details {
            Value::Object(map) => map,
            _ => Map::new(),
        },
        next_step,
    }
}

fn next_step(action: &str, text: impl Into<String>) -> Option<NextStep> {
    Some(NextStep {
        action: action.to_owned(),
        text: text.into(),
        command: None,
    })
}

/// A stored profile by name, validated again as it is read, with its revision.
struct Stored {
    name: String,
    revision: u64,
    profile: Profile,
}

async fn stored_profiles(shared: &Arc<Shared>) -> Result<Vec<Stored>, Box<ProtocolError>> {
    let rows = shared
        .with_store(|store| store.profiles().map_err(|e| e.to_string()))
        .await
        .map_err(internal)?
        .map_err(internal)?;
    rows.iter()
        .map(|row| {
            Ok(Stored {
                name: row.name.clone(),
                revision: row.revision,
                profile: profiles::stored_profile(row).map_err(internal)?,
            })
        })
        .collect()
}

/// `doctor.report`: the passive checks, all of them or the ones named.
pub async fn report(shared: &Arc<Shared>, _caller: &Caller, params: &Map<String, Value>) -> Answer {
    answer(report_inner(shared, params).await)
}

async fn report_inner(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DoctorReportParams = parse_params(params)?;
    let passive = passive_checks()?;
    let wanted: Vec<String> = match params.checks.flatten() {
        Some(named) if named.is_empty() => {
            return Err(error::error(
                "invalid_params",
                "checks names at least one check, or is null for every passive check.",
                Some("/params/checks"),
                json!({}),
            ));
        }
        Some(named) => {
            let unknown: Vec<String> = named
                .iter()
                .filter(|check| !passive.contains(check))
                .cloned()
                .collect();
            if !unknown.is_empty() {
                return Err(unknown_checks(
                    &unknown,
                    "doctor.report runs passive checks; these aren\u{2019}t among them.",
                ));
            }
            passive
                .iter()
                .filter(|check| named.contains(check))
                .cloned()
                .collect()
        }
        None => passive,
    };
    let stored = stored_profiles(shared).await?;
    let mut findings = Vec::with_capacity(wanted.len());
    for check in &wanted {
        findings.push(match check.as_str() {
            "runtime.version" => runtime_version(shared),
            "runtime.integrity" => runtime_integrity(shared),
            "runtime.full_disk_access" => full_disk_access(shared),
            "runtime.queue" => queue(shared).await?,
            "runtime.keep_awake" => keep_awake(shared),
            AUTO_UPDATE_CHECK => auto_update(shared).await,
            "runtime.bash" => runtime_bash(shared),
            SESSION_CHECK => session_snapshot(shared, &stored),
            PATHS_CHECK => profile_paths(shared, &stored),
            EXECUTABLES_CHECK => command_executables(shared, &stored).await?,
            DEVELOPER_CHECK => developer_tools(Path::new("/")),
            other => return Err(internal(format!("no evaluation for the check {other}"))),
        });
    }
    to_map(&DoctorReportResult {
        generated_at: to_time(shared.clock.now_ms()),
        findings,
        probes_available: probe_checks()?,
    })
}

fn runtime_version(shared: &Arc<Shared>) -> Finding {
    finding(
        "runtime.version",
        FindingSeverity::Ok,
        format!(
            "Overcoil {} speaks protocol version {}.",
            shared.product_version,
            RUNTIME_VERSIONS
                .iter()
                .map(u64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        json!({
            "runtime_version": shared.product_version,
            "protocol_versions": RUNTIME_VERSIONS,
        }),
        None,
    )
}

fn runtime_integrity(shared: &Arc<Shared>) -> Finding {
    match shared.lockdown() {
        None => finding(
            "runtime.integrity",
            FindingSeverity::Ok,
            "Policy records verified.",
            json!({"integrity": "verified"}),
            None,
        ),
        Some((lockdown, since)) => finding(
            "runtime.integrity",
            FindingSeverity::Error,
            format!(
                "Overcoil is in integrity lockdown ({}); nothing runs until a person recovers.",
                lockdown.cause.as_str()
            ),
            json!({"integrity": "lockdown", "cause": lockdown.cause.as_str(), "since": to_time(since)}),
            next_step(
                "resolve_lockdown",
                "Open Overcoil to recover from the lockdown.",
            ),
        ),
    }
}

/// The latest Full Disk Access check, which this passive report reads and never makes
/// (`spec/protocol/operations.md`).
fn full_disk_access(shared: &Arc<Shared>) -> Finding {
    let latest = shared.access.latest();
    let details = json!({"state": latest.as_str()});
    match latest {
        FullDiskAccess::Granted => finding(
            "runtime.full_disk_access",
            FindingSeverity::Ok,
            "Overcoil has Full Disk Access.",
            details,
            None,
        ),
        FullDiskAccess::Missing => finding(
            "runtime.full_disk_access",
            FindingSeverity::Error,
            "Overcoil doesn\u{2019}t have Full Disk Access.",
            details,
            next_step(
                "grant_full_disk_access",
                "Open Overcoil to grant Full Disk Access.",
            ),
        ),
        FullDiskAccess::Unknown => finding(
            "runtime.full_disk_access",
            FindingSeverity::Warning,
            "No Full Disk Access check has run, so whether Overcoil holds it is unknown.",
            details,
            None,
        ),
    }
}

async fn queue(shared: &Arc<Shared>) -> Result<Finding, Box<ProtocolError>> {
    let (running, queued) = shared
        .with_store(|store| store.run_counts())
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let limits = &shared.limits;
    let (running_limit, queue_limit) = (limits.running(), limits.queued());
    let full = queued >= queue_limit;
    Ok(finding(
        "runtime.queue",
        if full {
            FindingSeverity::Warning
        } else {
            FindingSeverity::Ok
        },
        format!("{running} of {running_limit} running, {queued} of {queue_limit} queued."),
        json!({
            "running": running,
            "queued": queued,
            "running_limit": running_limit,
            "queue_limit": queue_limit,
        }),
        None,
    ))
}

/// Whether the runtime keeps the Mac out of idle sleep while something runs, as `runtime.status`
/// reports it: a warning only while a run's setting wants the assertion and it could not be
/// taken. `on` is the top level's setting; a command's or schedule's entry may keep the Mac awake
/// for its own runs while it is off.
fn keep_awake(shared: &Arc<Shared>) -> Finding {
    let status = shared.keep_awake.status();
    let details = json!({"on": status.on, "holding": status.holding});
    if let Some(reason) = shared.keep_awake.refused() {
        return finding(
            "runtime.keep_awake",
            FindingSeverity::Warning,
            format!("Overcoil could not keep this Mac awake while something runs: {reason}."),
            details,
            None,
        );
    }
    let message = match (status.on, status.holding) {
        (false, false) => {
            "Overcoil lets this Mac sleep when it is idle unless a command or schedule asks to keep it awake."
        }
        (false, true) => "A command or schedule is keeping this Mac out of idle sleep.",
        (true, true) => "Overcoil is keeping this Mac out of idle sleep while something runs.",
        (true, false) => {
            "Overcoil keeps this Mac awake by default during runs. No run is keeping it awake now."
        }
    };
    finding(
        "runtime.keep_awake",
        FindingSeverity::Ok,
        message,
        details,
        None,
    )
}

/// The updater (`spec/scheduling/auto-update.md`): the setting in force, the last check, the next
/// one and the failure that stands, naming no path, tag or output.
async fn auto_update(shared: &Arc<Shared>) -> Finding {
    let on = crate::updater::auto_update_in_force(shared).await;
    let status = shared
        .updater
        .status(on, &shared.clock.time_zone(), shared.now_ms());
    let details = json!({
        "auto_update": status.auto_update,
        "last_check": status.last_check,
        "next_check_at": status.next_check_at,
        "outcome": status.failure.as_ref().map(|failure| failure.reason),
    });
    if shared.updater.setup().is_none() {
        return finding(
            AUTO_UPDATE_CHECK,
            FindingSeverity::Warning,
            "This runtime doesn\u{2019}t run from Overcoil in ~/Applications or /Applications, so it never checks for updates.",
            details,
            None,
        );
    }
    if !on {
        return finding(
            AUTO_UPDATE_CHECK,
            FindingSeverity::Ok,
            "Overcoil doesn\u{2019}t update itself: auto_update is off.",
            details,
            None,
        );
    }
    match &status.failure {
        Some(failure) => finding(
            AUTO_UPDATE_CHECK,
            FindingSeverity::Warning,
            format!(
                "Overcoil\u{2019}s last update ended with {}; the next check tries again.",
                failure.reason
            ),
            details,
            None,
        ),
        None => finding(
            AUTO_UPDATE_CHECK,
            FindingSeverity::Ok,
            "Overcoil checks for a newer signed release every day at 3:00.",
            details,
            None,
        ),
    }
}

fn session_snapshot(shared: &Arc<Shared>, stored: &[Stored]) -> Finding {
    let missing: Vec<Value> = stored
        .iter()
        .filter_map(|stored| {
            let absent: Vec<&String> = stored
                .profile
                .pass
                .iter()
                .filter(|name| !shared.session.contains_key(*name))
                .collect();
            (!absent.is_empty()).then(|| json!({"profile": stored.name, "names": absent}))
        })
        .collect();
    let started_by = shared.started_by;
    let how = match started_by {
        StartedBy::Launchd => {
            "launchd started the runtime, so profiles pass from the launchd user session"
        }
        StartedBy::Foreground => {
            "the runtime runs in the foreground, so profiles pass from the environment it was started in, which launchd\u{2019}s session may not hold"
        }
    };
    let (severity, summary) = if missing.is_empty() {
        (FindingSeverity::Ok, format!("{how}."))
    } else {
        (
            FindingSeverity::Warning,
            format!("{how}; some names a profile passes aren\u{2019}t there."),
        )
    };
    finding(
        SESSION_CHECK,
        severity,
        summary,
        json!({
            "started_by": started_by.as_str(),
            "variables": shared.session.len(),
            "missing": missing,
        }),
        None,
    )
}

fn home(shared: &Arc<Shared>) -> String {
    shared.user.home.to_string_lossy().into_owned()
}

/// Every `path_prepend` directory of each stored profile, checked where the runtime may read:
/// one in a protected location, without Full Disk Access, is listed as unchecked and never
/// looked at. This passive report makes no Full Disk Access check of its own; it reads the
/// latest.
fn profile_paths(shared: &Arc<Shared>, stored: &[Stored]) -> Finding {
    let home = home(shared);
    let reach = crate::access::reach(
        shared.access.latest(),
        overcoil_engine::locations::Protection::builtin(&shared.user.home),
    );
    let per_profile = |keep: &dyn Fn(&Path) -> bool| -> Vec<Value> {
        stored
            .iter()
            .filter_map(|stored| {
                let directories: Vec<String> = stored
                    .profile
                    .path_prepend
                    .iter()
                    .filter(|entry| keep(Path::new(&profile::expand(entry, &home))))
                    .cloned()
                    .collect();
                (!directories.is_empty()).then(|| {
                    json!({"profile": stored.name, "revision": stored.revision, "directories": directories})
                })
            })
            .collect()
    };
    let unchecked = per_profile(&|dir| !reach.may_read(dir));
    let missing = per_profile(&|dir| reach.may_read(dir) && !dir.is_dir());
    if !unchecked.is_empty() && missing.is_empty() {
        return finding(
            PATHS_CHECK,
            FindingSeverity::Warning,
            "Some directories a stored profile puts on PATH are in a protected location Overcoil reads only with Full Disk Access, so they weren\u{2019}t checked.",
            json!({"missing": [], "unchecked": unchecked}),
            next_step(
                "grant_full_disk_access",
                "Open Overcoil to grant Full Disk Access.",
            ),
        );
    }
    if missing.is_empty() {
        finding(
            PATHS_CHECK,
            FindingSeverity::Ok,
            "Every directory a stored profile puts on PATH exists.",
            json!({"missing": [], "unchecked": []}),
            None,
        )
    } else {
        finding(
            PATHS_CHECK,
            FindingSeverity::Warning,
            "Some directories a stored profile puts on PATH aren\u{2019}t directories on this Mac.",
            json!({"missing": missing, "unchecked": unchecked}),
            next_step(
                "install_executable",
                "Install the program there, or edit the profile in Overcoil.",
            ),
        )
    }
}

/// The bundled Bash, looked at and never started: its absence stops every `bash` run.
fn runtime_bash(shared: &Arc<Shared>) -> Finding {
    let path = shared.bash_dir.as_deref().map(|dir| {
        dir.join(bash::EXECUTABLE_NAME)
            .to_string_lossy()
            .into_owned()
    });
    match bash::executable(shared.bash_dir.as_deref()) {
        Ok(_) => finding(
            "runtime.bash",
            FindingSeverity::Ok,
            "The bundled Bash is in place.",
            json!({"path": path}),
            None,
        ),
        Err(_) => finding(
            "runtime.bash",
            FindingSeverity::Error,
            "The bundled Bash isn\u{2019}t an executable file where this runtime expects it, so no bash command can run.",
            json!({"path": path}),
            next_step(
                "none",
                "The bundled Bash is part of Overcoil.app; install Overcoil again.",
            ),
        ),
    }
}

/// Each command the gates would let run whose `argv` program doesn't resolve on the `PATH` its
/// granted profiles compose (`spec/environment/checks.md`). Nothing inside a protected location
/// is looked at without the grant the latest Full Disk Access check found.
async fn command_executables(
    shared: &Arc<Shared>,
    stored: &[Stored],
) -> Result<Finding, Box<ProtocolError>> {
    let (records, _, _, _) = crate::ops::review_facts(shared).await?;
    let chain = ChainView::new(&records);
    let catalogue = shared.catalogue();
    let home = home(shared);
    let reach = crate::access::reach(
        shared.access.latest(),
        overcoil_engine::locations::Protection::builtin(&shared.user.home),
    );
    let mut missing = Vec::new();
    let mut unchecked = Vec::new();
    for entry in &catalogue.entries {
        let (Some(id), Some(command), Some(digest)) = (
            &entry.id,
            crate::ops::process_command(entry),
            &entry.executable_digest,
        ) else {
            continue;
        };
        if !entry.is_present() || command.run.runner != Runner::Argv {
            continue;
        }
        let Some(admission) = chain.admission_in_force(id) else {
            continue;
        };
        let admitted = &admission.payload;
        if admitted.executable_digest != *digest || admitted.root != entry.root.root_id {
            continue;
        }
        // A profile changed since the approval needs the person's acknowledgment first, so
        // what it would put on PATH isn't what a run gets yet.
        let granted: Option<Vec<Granted<'_>>> = admitted
            .profiles
            .iter()
            .map(|used| {
                stored
                    .iter()
                    .find(|s| s.name == used.name && s.revision == used.revision)
                    .map(|s| Granted {
                        name: &s.name,
                        profile: &s.profile,
                    })
            })
            .collect();
        let Some(granted) = granted else {
            continue;
        };
        let Some(ArgvElement::Literal(program)) = command.run.argv.first() else {
            continue;
        };
        let path = environment::composed_path(shared.bash_dir.as_deref(), &granted, &home)
            .map_err(|e| internal(e.to_string()))?;
        let name = entry.name.clone().unwrap_or_default();
        match find_executable(program, &path, &reach) {
            Ok(Some(_)) => {}
            Ok(None) => {
                let profiles: Vec<&str> = granted.iter().map(|g| g.name).collect();
                missing.push(json!({
                    "command_id": id, "name": name, "program": program, "profiles": profiles,
                }));
            }
            Err(Protected::Location(location)) => unchecked.push(json!({
                "command_id": id, "name": name, "program": program,
                "location": location.location,
            })),
            Err(Protected::Unreadable(error)) => return Err(internal(error.to_string())),
        }
    }
    let details = json!({"missing": missing, "unchecked": unchecked});
    Ok(if !missing.is_empty() {
        finding(
            EXECUTABLES_CHECK,
            FindingSeverity::Error,
            "Some approved commands name a program their profiles\u{2019} PATH doesn\u{2019}t reach, so their runs fail.",
            details,
            next_step(
                "install_executable",
                "Install each program, or add the directory that holds it to a profile the command lists.",
            ),
        )
    } else if !unchecked.is_empty() {
        finding(
            EXECUTABLES_CHECK,
            FindingSeverity::Warning,
            "Finding some approved commands\u{2019} programs would look inside a protected location Overcoil reads only with Full Disk Access, so they weren\u{2019}t checked.",
            details,
            next_step(
                "grant_full_disk_access",
                "Open Overcoil to grant Full Disk Access.",
            ),
        )
    } else {
        finding(
            EXECUTABLES_CHECK,
            FindingSeverity::Ok,
            "Every approved command\u{2019}s program is on the PATH its profiles give it.",
            details,
            None,
        )
    })
}

/// The developer directory the `/usr/bin` developer programs run from, under `root`: the target
/// of `xcode-select`'s link when it exists, else the first default that exists, and only when it
/// holds `usr/bin`. Nothing is started.
pub(crate) fn developer_directory(root: &Path) -> Option<PathBuf> {
    let selected = match std::fs::read_link(root.join(XCODE_SELECT_LINK)) {
        Ok(target) if target.is_absolute() => {
            root.join(target.strip_prefix("/").unwrap_or(&target))
        }
        Ok(target) => root.join("var/db").join(target),
        Err(_) => DEFAULT_DEVELOPER_DIRECTORIES
            .iter()
            .map(|dir| root.join(dir))
            .find(|dir| dir.is_dir())?,
    };
    selected.join("usr/bin").is_dir().then_some(selected)
}

fn developer_tools(root: &Path) -> Finding {
    match developer_directory(root) {
        Some(dir) => finding(
            DEVELOPER_CHECK,
            FindingSeverity::Ok,
            "The command line developer tools are installed.",
            json!({"developer_directory": Path::new("/").join(dir.strip_prefix(root).unwrap_or(&dir)).to_string_lossy()}),
            None,
        ),
        None => finding(
            DEVELOPER_CHECK,
            FindingSeverity::Warning,
            "The command line developer tools aren\u{2019}t installed, so a command that runs git, make, python3 or another developer program in /usr/bin fails, and macOS offers to install them.",
            json!({"developer_directory": null}),
            next_step(
                "install_executable",
                "Install the command line developer tools: run xcode-select --install in Terminal.",
            ),
        ),
    }
}

/// `doctor.probe`: the named probes, each run for every recipe whose profile is stored.
pub async fn probe(shared: &Arc<Shared>, _caller: &Caller, params: &Map<String, Value>) -> Answer {
    answer(probe_inner(shared, params).await)
}

async fn probe_inner(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DoctorProbeParams = parse_params(params)?;
    if params.checks.is_empty() || params.checks.len() > 16 {
        return Err(error::error(
            "invalid_params",
            "doctor.probe takes 1 to 16 checks.",
            Some("/params/checks"),
            json!({}),
        ));
    }
    let probes = probe_checks()?;
    let unknown: Vec<String> = params
        .checks
        .iter()
        .filter(|check| !probes.contains(check))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(unknown_checks(
            &unknown,
            "doctor.probe runs probes; these aren\u{2019}t probes.",
        ));
    }
    let stored = stored_profiles(shared).await?;
    let recipes = recipes::recipes().map_err(registry_error)?;
    let targets: Vec<(&Recipe, &Stored)> = recipes
        .iter()
        .filter_map(|recipe| {
            stored
                .iter()
                .find(|stored| stored.name == recipe.profile)
                .map(|stored| (recipe, stored))
        })
        .collect();
    let mut findings = Vec::new();
    let mut ran = Vec::new();
    for check in probes.iter().filter(|check| params.checks.contains(check)) {
        if check == PRIVACY_CHECK {
            let (finding, probe) = privacy_grants(shared).await?;
            findings.push(finding);
            ran.push(probe);
            continue;
        }
        let mut disclosures = Vec::new();
        let mut any_ran = false;
        if targets.is_empty() {
            findings.push(finding(
                check,
                FindingSeverity::Ok,
                "No agent CLI\u{2019}s profile is stored, so nothing was probed.",
                json!({"recipes": []}),
                None,
            ));
        }
        for (recipe, stored) in &targets {
            let outcome = probe_one(shared, check, recipe, stored).await?;
            if let Some(disclosure) = outcome.disclosure {
                any_ran = true;
                disclosures.push(disclosure);
            }
            findings.push(outcome.finding);
        }
        ran.push(Probe {
            check: check.clone(),
            ran: any_ran,
            disclosure: if disclosures.is_empty() {
                "Ran nothing: no agent CLI a probe may start was found on a stored profile\u{2019}s PATH.".to_owned()
            } else {
                disclosures.join(" ")
            },
        });
    }
    to_map(&DoctorProbeResult {
        findings,
        probes: ran,
    })
}

struct ProbeOutcome {
    finding: Finding,
    /// What was run, when anything was.
    disclosure: Option<String>,
}

/// `runtime.privacy_grants`: each program a run without approval starts from, started as such
/// a run starts and replaced by the probe program, which asks macOS what it would answer that
/// program for each service, with no dialog and no record (decision 0028). A grant is a warning
/// naming the program, its command and the services; a program that has nothing to start, or
/// whose probe can't answer, makes the finding say it can't tell.
async fn privacy_grants(shared: &Arc<Shared>) -> Result<(Finding, Probe), Box<ProtocolError>> {
    let Some(starter) = shared.unapproved.clone() else {
        return Ok((
            finding(
                PRIVACY_CHECK,
                FindingSeverity::Warning,
                "Overcoil can\u{2019}t tell which privacy grants runs without approval would start with: this runtime can\u{2019}t start one.",
                json!({"reason": "cannot_tell", "grants": []}),
                None,
            ),
            Probe {
                check: PRIVACY_CHECK.to_owned(),
                ran: false,
                disclosure: "Ran nothing: this runtime can\u{2019}t start a run without approval."
                    .to_owned(),
            },
        ));
    };
    let dir = ProbeDir::create(shared).map_err(internal)?;
    let env = probe_environment(shared, None, &dir.0).map_err(internal)?;
    let probed = tokio::task::spawn_blocking(move || {
        starter
            .programs()
            .into_iter()
            .map(|program| {
                let answers = program
                    .start
                    .as_ref()
                    .map(|start| starter.preflight(start, &env));
                (program, answers)
            })
            .collect::<Vec<_>>()
    })
    .await
    .map_err(|error| internal(format!("privacy probe task: {error}")))?;
    drop(dir);
    let started = probed
        .iter()
        .filter(|(_, answers)| answers.is_some())
        .count();
    let mut cannot_tell = false;
    let mut grants = Vec::new();
    for (program, answers) in &probed {
        match answers {
            Some(Ok(answers)) => {
                let services: Vec<&str> = answers
                    .iter()
                    .filter(|(_, answer)| *answer == crate::privacy::Answer::Granted)
                    .map(|(service, _)| service.name)
                    .collect();
                if !services.is_empty() {
                    grants.push(json!({
                        "path": program.path.to_string_lossy(),
                        "command_id": program.command_id,
                        "services": services,
                    }));
                }
            }
            Some(Err(_)) | None => cannot_tell = true,
        }
    }
    let finding = if cannot_tell {
        finding(
            PRIVACY_CHECK,
            FindingSeverity::Warning,
            "Overcoil can\u{2019}t tell which privacy grants runs without approval would start with: macOS couldn\u{2019}t be asked for every program they start from.",
            json!({"reason": "cannot_tell", "grants": grants}),
            None,
        )
    } else if grants.is_empty() {
        finding(
            PRIVACY_CHECK,
            FindingSeverity::Ok,
            "No program runs without approval start from holds a privacy grant Overcoil asked about.",
            json!({"grants": []}),
            None,
        )
    } else {
        finding(
            PRIVACY_CHECK,
            FindingSeverity::Warning,
            format!(
                "{} program{} runs without approval start from hold{} privacy grants: every run without approval that starts from one has them. Remove them in System Settings, Privacy & Security, if no command should.",
                grants.len(),
                if grants.len() == 1 { "" } else { "s" },
                if grants.len() == 1 { "s" } else { "" },
            ),
            json!({"grants": grants}),
            None,
        )
    };
    let disclosure = if started == 0 {
        "Ran nothing: no program a run without approval starts from could be started.".to_owned()
    } else {
        format!(
            "Started {started} program{} a run without approval starts from, once each, disclaimed, as the login user in /, and had each ask macOS, without a dialog, which privacy grants it holds.",
            if started == 1 { "" } else { "s" },
        )
    };
    Ok((
        finding,
        Probe {
            check: PRIVACY_CHECK.to_owned(),
            ran: started > 0,
            disclosure,
        },
    ))
}

/// The environment a run naming only `stored`'s profile gets, or none, without parameter or run
/// bindings, and the `PATH` the program is looked up on.
fn probe_environment(
    shared: &Arc<Shared>,
    stored: Option<&Stored>,
    tmpdir: &Path,
) -> Result<BTreeMap<String, String>, String> {
    let home = home(shared);
    let tmpdir = format!("{}/", tmpdir.to_string_lossy().trim_end_matches('/'));
    let baseline: BTreeMap<String, Option<String>> = [
        ("HOME", home.clone()),
        ("USER", shared.user.name.clone()),
        ("LOGNAME", shared.user.name.clone()),
        ("TMPDIR", tmpdir),
        ("LANG", LANG.to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), Some(value)))
    .collect();
    let granted: Vec<Granted<'_>> = stored
        .iter()
        .map(|stored| Granted {
            name: &stored.name,
            profile: &stored.profile,
        })
        .collect();
    let composed = environment::compose(&Layers {
        baseline: &baseline,
        bash_dir: shared.bash_dir.as_deref(),
        home: &home,
        grants: Grants {
            session: &shared.session,
            profiles: &granted,
        },
        env: &BTreeMap::new(),
    })
    .map_err(|e| e.to_string())?;
    Ok(composed
        .into_iter()
        .filter_map(|(name, composed)| composed.value.map(|value| (name, value)))
        .collect())
}

/// A private directory for one probe's `TMPDIR`, removed when dropped.
struct ProbeDir(PathBuf);

impl ProbeDir {
    fn create(shared: &Arc<Shared>) -> Result<Self, String> {
        use std::os::unix::fs::DirBuilderExt;
        let mut suffix = [0u8; 8];
        platform::random_bytes(&mut suffix).map_err(|e| e.to_string())?;
        let name: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let dir = shared.paths.run_dir.join(format!("probe-{name}"));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for ProbeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn probe_one(
    shared: &Arc<Shared>,
    check: &str,
    recipe: &Recipe,
    stored: &Stored,
) -> Result<ProbeOutcome, Box<ProtocolError>> {
    let base = json!({"recipe": recipe.name, "profile": stored.name});
    let with = |extra: Value| -> Value {
        let mut details = base.clone();
        if let (Some(details), Value::Object(extra)) = (details.as_object_mut(), extra) {
            details.extend(extra);
        }
        details
    };
    let dir = ProbeDir::create(shared).map_err(internal)?;
    let env = probe_environment(shared, Some(stored), &dir.0).map_err(internal)?;
    let path = env.get("PATH").cloned().unwrap_or_default();
    // A probe runs only when asked, so it checks Full Disk Access for itself, and its search
    // never looks inside a protected location without the grant.
    let reach = shared.reach();
    let found = match find_executable(&recipe.executable, &path, &reach) {
        Ok(found) => found,
        Err(protected) => {
            let location = match protected {
                Protected::Location(location) => Some(location.location.clone()),
                Protected::Unreadable(_) => None,
            };
            return Ok(ProbeOutcome {
                finding: finding(
                    check,
                    FindingSeverity::Error,
                    format!(
                        "Finding {} on the {} profile\u{2019}s PATH would look inside a protected location Overcoil reads only with Full Disk Access.",
                        recipe.title, stored.name
                    ),
                    with(json!({"executable": null, "path": path, "location": location})),
                    next_step(
                        "grant_full_disk_access",
                        "Open Overcoil to grant Full Disk Access.",
                    ),
                ),
                disclosure: None,
            });
        }
    };
    let Some(executable) = found else {
        return Ok(ProbeOutcome {
            finding: finding(
                check,
                FindingSeverity::Error,
                format!(
                    "{} isn\u{2019}t on the {} profile\u{2019}s PATH.",
                    recipe.title, stored.name
                ),
                with(json!({"executable": null, "path": path})),
                next_step(
                    "install_executable",
                    format!(
                        "Install {} in a directory the {} profile puts on PATH, or edit the profile in Overcoil.",
                        recipe.title, stored.name
                    ),
                ),
            ),
            disclosure: None,
        });
    };
    let args = if check == VERSION_CHECK {
        recipe.version.argv.clone()
    } else {
        recipe.sign_in.probe.argv.clone()
    };
    let cwd = PathBuf::from("/");
    // The program is whatever the profile's PATH names, which an agent may change while no
    // approved command uses the profile, so it never runs under the helper's Full Disk Access: it
    // starts disclaimed, and never from inside Overcoil's bundle, where macOS would judge it as
    // Overcoil all the same (decision 0025).
    // Nor does it start from inside a command's bundle no signature seals, which macOS would
    // refuse with the damaged dialog (decisions 0056 and 0065).
    let protection = overcoil_engine::locations::Protection::builtin(Path::new(&home(shared)));
    let refused = shared.unapproved.as_ref().and_then(|starter| {
        match starter.program("", &executable, &protection, &cwd, false) {
            Program::Outside | Program::OtherCommand => None,
            Program::Refused => Some(format!(
                "{} starts from inside a command\u{2019}s own bundle, whose signature Overcoil can\u{2019}t verify",
                executable.display()
            )),
            Program::BundledBash
            | Program::Overcoil
            | Program::Apart
            | Program::Protected(_)
            | Program::Unreadable => Some(format!(
                "{} starts from inside Overcoil, whose Full Disk Access a probe never gets",
                executable.display()
            )),
        }
    });
    let (probed, disclosure) = if let Some(refused) = refused {
        (Err(ProbeError::Spawn(refused)), None)
    } else {
        let disclosure = format!(
            "Ran {} {} once, as the login user in /, with the {} profile\u{2019}s environment.",
            executable.display(),
            args.join(" "),
            stored.name
        );
        let invocation = Invocation {
            executable: executable.clone(),
            args,
            cwd,
            env,
        };
        let probed = probe::run(
            &invocation,
            platform::groups(platform::Responsibility::Disclaimed),
        )
        .await;
        (probed, Some(disclosure))
    };
    drop(dir);
    let executable = executable.to_string_lossy().into_owned();
    let finding = if check == SIGN_IN_CHECK {
        sign_in_finding(recipe, stored, &executable, probed, &with)?
    } else {
        version_finding(recipe, &executable, probed, &with)?
    };
    Ok(ProbeOutcome {
        finding,
        disclosure,
    })
}

fn unreadable(
    check: &str,
    summary: String,
    reason: String,
    details: Value,
    with: &dyn Fn(Value) -> Value,
) -> Finding {
    let mut details = with(details);
    if let Some(map) = details.as_object_mut() {
        map.insert("reason".to_owned(), Value::String(reason));
    }
    finding(check, FindingSeverity::Warning, summary, details, None)
}

fn version_finding(
    recipe: &Recipe,
    executable: &str,
    probed: Result<Probed, ProbeError>,
    with: &dyn Fn(Value) -> Value,
) -> Result<Finding, Box<ProtocolError>> {
    let details = json!({"executable": executable, "tested_versions": recipe.tested_versions});
    let summary = format!("{}\u{2019}s version couldn\u{2019}t be read.", recipe.title);
    let probed = match probed {
        Ok(probed) => probed,
        Err(e) => {
            return Ok(unreadable(
                VERSION_CHECK,
                summary,
                e.to_string(),
                details,
                with,
            ));
        }
    };
    let Some(version) = probe::read_version(recipe, &probed.stdout).map_err(registry_error)? else {
        return Ok(unreadable(
            VERSION_CHECK,
            summary,
            "no line of its output matched the recipe\u{2019}s version pattern".to_owned(),
            details,
            with,
        ));
    };
    let tested = recipe.tested_versions.contains(&version);
    let newer = newer_than_every(&version, &recipe.tested_versions);
    let details = with(json!({
        "executable": executable,
        "installed_version": version,
        "tested_versions": recipe.tested_versions,
        "tested": tested,
        "newer": newer,
    }));
    Ok(if tested {
        finding(
            VERSION_CHECK,
            FindingSeverity::Ok,
            format!(
                "{} {version} is installed, a version the recipe was demonstrated against.",
                recipe.title
            ),
            details,
            None,
        )
    } else if newer {
        finding(
            VERSION_CHECK,
            FindingSeverity::Warning,
            format!(
                "{} {version} is installed, newer than every version the recipe was demonstrated against ({}). Verify the saved examples of the commands that call it again.",
                recipe.title,
                recipe.tested_versions.join(", ")
            ),
            details,
            None,
        )
    } else {
        finding(
            VERSION_CHECK,
            FindingSeverity::Warning,
            format!(
                "{} {version} is installed; the recipe was demonstrated against {}, and says nothing about other versions.",
                recipe.title,
                recipe.tested_versions.join(", ")
            ),
            details,
            None,
        )
    })
}

/// Whether `version` is newer than every one of `tested`, comparing dot-separated numbers in
/// order with a missing one as 0 (`spec/environment/checks.md`); false when any of them holds
/// anything but digits and dots, so an unordered version is never called newer.
fn newer_than_every(version: &str, tested: &[String]) -> bool {
    fn numbers(version: &str) -> Option<Vec<u64>> {
        version
            .split('.')
            .map(|part| {
                part.bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| part.parse::<u64>().ok())
                    .flatten()
            })
            .collect()
    }
    fn later(a: &[u64], b: &[u64]) -> bool {
        let length = a.len().max(b.len());
        let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
        (0..length)
            .map(|i| at(a, i).cmp(&at(b, i)))
            .find(|order| order.is_ne())
            .is_some_and(|order| order.is_gt())
    }
    let Some(installed) = numbers(version) else {
        return false;
    };
    !tested.is_empty()
        && tested
            .iter()
            .all(|other| numbers(other).is_some_and(|other| later(&installed, &other)))
}

#[cfg(test)]
mod version_tests {
    use super::newer_than_every;

    #[test]
    fn a_version_is_newer_only_than_every_tested_one() {
        let tested = [
            "2.1.273".to_owned(),
            "2.1.301".to_owned(),
            "2.1.326".to_owned(),
        ];
        assert!(newer_than_every("2.1.336", &tested));
        assert!(newer_than_every("2.2", &tested));
        assert!(newer_than_every("10.0.0", &tested));
        assert!(!newer_than_every("2.1.326", &tested));
        assert!(!newer_than_every("2.1.300", &tested));
        assert!(!newer_than_every("2.1.0", &tested));
        assert!(!newer_than_every("2.1.336-beta", &tested));
        assert!(!newer_than_every("2.1.336", &[]));
        assert!(!newer_than_every("2.1.326.0", &tested[2..]));
    }
}

fn sign_in_finding(
    recipe: &Recipe,
    stored: &Stored,
    executable: &str,
    probed: Result<Probed, ProbeError>,
    with: &dyn Fn(Value) -> Value,
) -> Result<Finding, Box<ProtocolError>> {
    let details = json!({"executable": executable});
    let summary = format!(
        "Whether {} is signed in couldn\u{2019}t be read.",
        recipe.title
    );
    let probed = match probed {
        Ok(probed) => probed,
        Err(e) => {
            return Ok(unreadable(
                SIGN_IN_CHECK,
                summary,
                e.to_string(),
                details,
                with,
            ));
        }
    };
    let Some(signed) = probe::read_sign_in(recipe, &probed.stdout).map_err(registry_error)? else {
        return Ok(unreadable(
            SIGN_IN_CHECK,
            summary,
            "its output wasn\u{2019}t what the recipe\u{2019}s sign-in probe reads".to_owned(),
            details,
            with,
        ));
    };
    let details = with(json!({
        "executable": executable,
        "signed_in": signed.signed_in,
        "method": signed.method,
    }));
    Ok(if signed.signed_in {
        finding(
            SIGN_IN_CHECK,
            FindingSeverity::Ok,
            match &signed.method {
                Some(method) => format!("{} is signed in ({method}).", recipe.title),
                None => format!("{} is signed in.", recipe.title),
            },
            details,
            None,
        )
    } else {
        finding(
            SIGN_IN_CHECK,
            FindingSeverity::Error,
            format!(
                "{} isn\u{2019}t signed in for the login user, so a run that calls it with the {} profile fails.",
                recipe.title, stored.name
            ),
            details,
            next_step("none", recipe.sign_in.subscription.clone()),
        )
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::*;

    /// A disposable stand-in for `/`.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-doctor-developer-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("var/db")).unwrap();
            Self(dir)
        }

        fn tools(&self, dir: &str) {
            fs::create_dir_all(self.0.join(dir).join("usr/bin")).unwrap();
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const XCODE: &str = "Applications/Xcode.app/Contents/Developer";
    const TOOLS: &str = "Library/Developer/CommandLineTools";

    #[test]
    fn without_a_link_the_first_default_that_exists_is_used() {
        let root = Root::new("defaults");
        assert_eq!(developer_directory(&root.0), None);
        root.tools(TOOLS);
        assert_eq!(developer_directory(&root.0), Some(root.0.join(TOOLS)));
        root.tools(XCODE);
        assert_eq!(developer_directory(&root.0), Some(root.0.join(XCODE)));
        // A default without usr/bin is still the one selected, and it holds no tools.
        let root = Root::new("empty-xcode");
        root.tools(TOOLS);
        fs::create_dir_all(root.0.join(XCODE)).unwrap();
        assert_eq!(developer_directory(&root.0), None);
    }

    #[test]
    fn the_link_selects_the_directory_and_nothing_falls_back() {
        let root = Root::new("link");
        root.tools(XCODE);
        root.tools(TOOLS);
        let link = root.0.join(XCODE_SELECT_LINK);
        // The link names an absolute path, which is read under the stand-in root.
        symlink(Path::new("/").join(TOOLS), &link).unwrap();
        assert_eq!(developer_directory(&root.0), Some(root.0.join(TOOLS)));
        // A link to a directory that is gone selects nothing, as it does for the stubs.
        fs::remove_file(&link).unwrap();
        symlink("/Applications/Gone.app/Contents/Developer", &link).unwrap();
        assert_eq!(developer_directory(&root.0), None);
    }

    #[test]
    fn the_finding_names_the_directory_or_the_fix() {
        let root = Root::new("finding");
        let missing = developer_tools(&root.0);
        assert_eq!(missing.severity, FindingSeverity::Warning);
        assert_eq!(missing.details["developer_directory"], Value::Null);
        assert_eq!(missing.next_step.unwrap().action, "install_executable");
        root.tools(TOOLS);
        let found = developer_tools(&root.0);
        assert_eq!(found.severity, FindingSeverity::Ok);
        assert_eq!(
            found.details["developer_directory"],
            "/Library/Developer/CommandLineTools"
        );
    }
}
