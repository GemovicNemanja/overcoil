//! `overcoil doctor [--probe <check>]...` (`spec/protocol/cli.md`): the runtime's passive
//! report, the probes named on the command line, and the two checks only the client can make,
//! whether it reaches the runtime and whether its credential authenticates.
//!
//! The report starts nothing. A probe may start an agent CLI inside the runtime, so one runs only
//! when `--probe` names it, and the document says what each ran. When the runtime can't be
//! reached, or is in integrity lockdown, the document still reports what the client found.

use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use overcoil_protocol::cli_output::DoctorResult;
use overcoil_protocol::envelope::{NextStep, ProtocolError};
use overcoil_protocol::ops::{
    DoctorProbeParams, DoctorProbeResult, DoctorReportParams, DoctorReportResult, Finding,
    FindingSeverity, OperationName, RuntimeStatusResult,
};
use overcoil_protocol::time::to_time;
use overcoil_runtime::platform;
use overcoil_runtime::support::Paths;

use crate::client::{self, ClientError, Connection, CredentialProblem, typed};
use crate::commands::run::Context;
use crate::document::Outcome;
use crate::{Streams, registry};

const COMMAND: &str = "doctor";
const CONNECTION: &str = "runtime.connection";
const CREDENTIAL: &str = "client.credential";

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

fn step(action: &str, text: &str, command: Option<&str>) -> Option<NextStep> {
    Some(NextStep {
        action: action.to_owned(),
        text: text.to_owned(),
        command: command.map(str::to_owned),
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

fn connected() -> Finding {
    finding(
        CONNECTION,
        FindingSeverity::Ok,
        "The runtime answered.",
        json!({}),
        None,
    )
}

/// What the credential file says on its own, for when authentication didn't happen.
fn credential_file(support: &Path, name: &str, why_untried: &str) -> Finding {
    let paths = Paths::under(support);
    match client::read_credential(&paths.clients, name, platform::current_uid()) {
        Ok(_) => finding(
            CREDENTIAL,
            FindingSeverity::Ok,
            format!(
                "The credential file for {name} is present and trusted; it wasn't tried, because {why_untried}."
            ),
            json!({"client": name, "authenticated": false}),
            None,
        ),
        Err(ClientError::Credential { problem, .. }) => credential_problem(name, problem),
        Err(error) => finding(
            CREDENTIAL,
            FindingSeverity::Error,
            format!("The credential file for {name} couldn't be read: {error}."),
            json!({"client": name, "authenticated": false}),
            None,
        ),
    }
}

fn credential_problem(name: &str, problem: CredentialProblem) -> Finding {
    finding(
        CREDENTIAL,
        FindingSeverity::Error,
        match problem {
            CredentialProblem::NoCredential => format!("No credential is stored for {name}."),
            CredentialProblem::Untrusted => {
                format!("The credential file for {name} isn't trusted.")
            }
        },
        json!({"client": name, "authenticated": false, "reason": problem.as_str()}),
        step(
            "enroll_client",
            "Run overcoil client enroll.",
            Some("overcoil client enroll"),
        ),
    )
}

/// The lockdown, when the runtime is in one: a greeted session may read `runtime.status` then
/// without authenticating (`spec/protocol/operations.md`), so a client whose credential can't
/// be used still learns why nothing runs. Outside a lockdown the runtime answers nothing before
/// authentication, and there is nothing to add.
async fn lockdown(support: &Path, context: &Context) -> Option<Finding> {
    let paths = Paths::under(support);
    let mut connection = Connection::open(&paths.protocol_socket, platform::current_uid())
        .await
        .ok()?;
    connection.hello(&context.identity).await.ok()?;
    let response = connection
        .call(OperationName::RuntimeStatus.as_str(), Map::new(), None)
        .await
        .ok()?;
    let status: RuntimeStatusResult = typed(response.result?).ok()?;
    let lockdown = status.lockdown?;
    Some(finding(
        "runtime.integrity",
        FindingSeverity::Error,
        format!(
            "Overcoil is in integrity lockdown ({}); nothing runs until a person recovers.",
            lockdown.cause.as_str()
        ),
        json!({"integrity": "lockdown", "cause": lockdown.cause.as_str(), "since": lockdown.since}),
        step(
            "resolve_lockdown",
            "Open Overcoil to recover from the lockdown.",
            None,
        ),
    ))
}

/// `doctor`, with the probes `--probe` names.
pub async fn run(probes: &[String], context: &Context) -> Outcome {
    match inner(probes, context).await {
        Ok(result) => Outcome::ok(COMMAND, result),
        Err(error) => Outcome::error(COMMAND, error),
    }
}

async fn inner(
    probes: &[String],
    context: &Context,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let support = context
        .support
        .as_ref()
        .map_err(|reason| ClientError::Support(reason.clone()).into_error())?;
    let name = context.identity.name.as_str();
    let local_only = |findings: Vec<Finding>| {
        to_map(&DoctorResult {
            generated_at: to_time(now_ms()),
            findings,
            probes_available: Vec::new(),
            probes: None,
        })
    };
    let mut session = match client::open_session(support, &context.identity).await {
        Ok(session) => session,
        Err(ClientError::Unavailable(reason)) => {
            return local_only(vec![
                finding(
                    CONNECTION,
                    FindingSeverity::Error,
                    "Overcoil isn't running.",
                    json!({"reason": reason.as_str()}),
                    step(
                        "open_app",
                        "Open Overcoil.app, which starts the runtime or explains how to turn it back on.",
                        None,
                    ),
                ),
                credential_file(support, name, "the runtime isn't reachable"),
            ]);
        }
        Err(ClientError::Credential { problem, .. }) => {
            let mut findings = vec![connected(), credential_problem(name, problem)];
            findings.extend(lockdown(support, context).await);
            return local_only(findings);
        }
        Err(ClientError::Refused(error)) if error.code == "integrity_lockdown" => {
            let mut findings = vec![
                connected(),
                credential_file(support, name, "the runtime is in integrity lockdown"),
            ];
            findings.extend(lockdown(support, context).await);
            return local_only(findings);
        }
        Err(ClientError::Refused(error)) => {
            return local_only(vec![
                connected(),
                finding(
                    CREDENTIAL,
                    FindingSeverity::Error,
                    format!(
                        "The credential for {name} didn't authenticate: {}",
                        error.message
                    ),
                    json!({"client": name, "authenticated": false, "reason": error.code}),
                    error.next_step.clone(),
                ),
            ]);
        }
        Err(error) => return Err(error.into_error()),
    };
    let authenticated = finding(
        CREDENTIAL,
        FindingSeverity::Ok,
        format!("The credential for {name} authenticates."),
        json!({"client": name, "authenticated": true}),
        None,
    );
    let report_params = client::to_map(&DoctorReportParams { checks: Some(None) })
        .map_err(ClientError::into_error)?;
    let response = session
        .connection
        .call(OperationName::DoctorReport.as_str(), report_params, None)
        .await
        .map_err(ClientError::into_error)?;
    let report: DoctorReportResult =
        typed(response.result.unwrap_or_default()).map_err(ClientError::into_error)?;
    let mut findings = vec![connected(), authenticated];
    findings.extend(report.findings);
    let mut probed = None;
    if !probes.is_empty() {
        let params = client::to_map(&DoctorProbeParams {
            checks: probes.to_vec(),
        })
        .map_err(ClientError::into_error)?;
        let response = session
            .connection
            .call(OperationName::DoctorProbe.as_str(), params, None)
            .await
            .map_err(ClientError::into_error)?;
        let result: DoctorProbeResult =
            typed(response.result.unwrap_or_default()).map_err(ClientError::into_error)?;
        findings.extend(result.findings);
        probed = Some(result.probes);
    }
    to_map(&DoctorResult {
        generated_at: report.generated_at,
        findings,
        probes_available: report.probes_available,
        probes: probed,
    })
}

fn to_map<T: serde::Serialize>(value: &T) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(registry::simple(
            "internal_error",
            "The doctor report couldn't be serialized.",
        )),
    }
}

/// One line per finding, `severity check: summary`, then each probe's disclosure and the next
/// step of every finding that has one.
pub fn render(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    let text = |value: &Value, key: &str| {
        value
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or("-")
            .to_owned()
    };
    for finding in result
        .get("findings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        writeln!(
            streams.stdout,
            "{:<7} {}: {}",
            text(finding, "severity"),
            text(finding, "check"),
            text(finding, "summary")
        )?;
        if let Some(step) = finding.get("next_step").filter(|step| !step.is_null()) {
            writeln!(streams.stdout, "        next: {}", text(step, "text"))?;
        }
    }
    for probe in result
        .get("probes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        writeln!(
            streams.stdout,
            "probe   {}: {}",
            text(probe, "check"),
            text(probe, "disclosure")
        )?;
    }
    let available: Vec<String> = result
        .get("probes_available")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    if !available.is_empty() && result.get("probes").is_none() {
        writeln!(
            streams.stderr,
            "probes run only when asked: overcoil doctor --probe <check>, with {}",
            available.join(", ")
        )?;
    }
    Ok(())
}
