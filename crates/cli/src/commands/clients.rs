//! `overcoil client list` and `client enroll` (`spec/protocol/cli.md`).
//!
//! `client enroll` is the one command that doesn't authenticate: it greets the runtime, asks to be
//! enrolled with a key it draws, writes the credential file as soon as the runtime answers, and
//! shows the pairing code. The person decides in the app; nothing here approves anything.

use std::io::{self, Write};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    ClientEnrollBeginParams, ClientEnrollBeginResult, ClientEnrollStatusParams, ClientKind,
    EnrollmentProgress, OperationName,
};
use overcoil_runtime::support::Paths;
use overcoil_runtime::{auth, base64, platform};

use crate::args::EnrollArgs;
use crate::client::{self, ClientError, ClientIdentity, Connection};
use crate::commands::run::Context;
use crate::document::Outcome;
use crate::{Streams, registry};

/// How long one `client.enroll.status` holds its answer while `--wait` waits.
const WAIT_MS: u64 = 30_000;

fn text<'a>(value: &'a Map<String, Value>, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("-")
}

/// `client list`.
pub async fn list(context: &Context) -> Outcome {
    let support = match &context.support {
        Ok(support) => support,
        Err(reason) => {
            return Outcome::error(
                "client list",
                ClientError::Support(reason.clone()).into_error(),
            );
        }
    };
    let mut session = match client::open_session(support, &context.identity).await {
        Ok(session) => session,
        Err(error) => return Outcome::error("client list", error.into_error()),
    };
    match session
        .connection
        .call(OperationName::ClientList.as_str(), Map::new(), None)
        .await
    {
        Ok(response) => Outcome::ok("client list", response.result.unwrap_or_default()),
        Err(error) => Outcome::error("client list", error.into_error()),
    }
}

/// `client list` in human mode: one line per client.
pub fn render_list(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    for item in result
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
    {
        writeln!(
            streams.stdout,
            "{}\t{}\t{}\t{}",
            text(item, "name"),
            text(item, "kind"),
            text(item, "state"),
            text(item, "principal_id")
        )?;
    }
    Ok(())
}

fn internal(message: String) -> Box<ProtocolError> {
    registry::error(
        "internal_error",
        message,
        None,
        json!({"incident": "enroll"}),
    )
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// `client enroll [--name <name>] [--kind <kind>] [--wait]`. With `--wait` the pairing code goes
/// to `stderr` before the wait, in either mode, since the person needs it to decide.
pub async fn enroll(args: &EnrollArgs, context: &Context, stderr: &mut dyn Write) -> Outcome {
    match enroll_inner(args, context, stderr).await {
        Ok(outcome) => outcome,
        Err(error) => Outcome::error("client enroll", error),
    }
}

async fn enroll_inner(
    args: &EnrollArgs,
    context: &Context,
    stderr: &mut dyn Write,
) -> Result<Outcome, Box<ProtocolError>> {
    let support = context
        .support
        .as_ref()
        .map_err(|reason| ClientError::Support(reason.clone()).into_error())?;
    let name = args
        .name
        .clone()
        .unwrap_or_else(|| context.identity.name.clone());
    let kind = args.kind.unwrap_or(ClientKind::Cli);
    let paths = Paths::under(support);
    let uid = platform::current_uid();
    let identity = ClientIdentity {
        name: name.clone(),
        ..context.identity.clone()
    };
    let mut connection = Connection::open(&paths.protocol_socket, uid)
        .await
        .map_err(ClientError::into_error)?;
    let hello = connection
        .hello(&identity)
        .await
        .map_err(ClientError::into_error)?;
    let mut key = [0u8; 32];
    platform::random_bytes(&mut key)
        .map_err(|error| internal(format!("No random bytes for a key: {error}.")))?;
    let params = ClientEnrollBeginParams {
        name: name.clone(),
        kind,
        display_name: name.clone(),
        client_version: identity.version.clone(),
        claimed_info: Map::new(),
        key: base64::encode_url(&key),
    };
    let begun: ClientEnrollBeginResult = client::typed(
        connection
            .call(
                OperationName::ClientEnrollBegin.as_str(),
                client::to_map(&params).map_err(ClientError::into_error)?,
                None,
            )
            .await
            .map_err(ClientError::into_error)?
            .result
            .unwrap_or_default(),
    )
    .map_err(ClientError::into_error)?;
    let credential = Credential {
        overcoil_credential: CREDENTIAL_VERSION,
        principal_id: begun.principal_id.clone(),
        name: name.clone(),
        key: base64::encode_url(&key),
        enrollment_id: begun.enrollment_id.clone(),
        created_at: overcoil_protocol::time::to_time(now_ms()),
    };
    client::write_credential(&paths.clients, &credential).map_err(|error| {
        internal(format!(
            "The credential file for {name} could not be written: {error}."
        ))
    })?;
    let begun_map = client::to_map(&begun).map_err(ClientError::into_error)?;
    if !args.wait {
        let mut outcome = Outcome::ok("client enroll", begun_map);
        outcome.state = Some(EnrollmentProgress::AwaitingPerson.as_str().to_owned());
        return Ok(outcome);
    }
    let _ = writeln!(stderr, "{}", pairing_line(&begun.pairing_code));
    let _ = stderr.flush();
    let challenge = hello
        .challenge
        .as_deref()
        .and_then(base64::decode_url)
        .ok_or_else(|| internal("The hello carried no challenge.".to_owned()))?;
    let proof = auth::proof(&key, &hello.session_id, &begun.principal_id, &challenge);
    loop {
        let params = ClientEnrollStatusParams {
            enrollment_id: begun.enrollment_id.clone(),
            principal_id: begun.principal_id.clone(),
            proof: proof.clone(),
            wait_ms: Some(WAIT_MS),
        };
        let status = connection
            .call(
                OperationName::ClientEnrollStatus.as_str(),
                client::to_map(&params).map_err(ClientError::into_error)?,
                None,
            )
            .await
            .map_err(ClientError::into_error)?
            .result
            .unwrap_or_default();
        let state = status
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        match state.as_str() {
            "awaiting_person" => continue,
            "approved" => {
                let mut outcome = Outcome::ok("client enroll", status);
                outcome.state = Some(state);
                return Ok(outcome);
            }
            ended => {
                client::remove_credential(&paths.clients, &name, &begun.principal_id, uid);
                let note = status.get("note").and_then(Value::as_str);
                return Err(if ended == "rejected" {
                    registry::simple(
                        "enrollment_rejected",
                        match note {
                            Some(note) => format!("The person rejected the enrollment: {note}"),
                            None => "The person rejected the enrollment.".to_owned(),
                        },
                    )
                } else {
                    registry::simple(
                        "enrollment_expired",
                        "The enrollment expired before the person decided.",
                    )
                });
            }
        }
    }
}

fn pairing_line(code: &str) -> String {
    format!("pairing code {code}: check that Overcoil shows the same code, then approve there")
}

/// `client enroll` in human mode: the pairing code to match in the app, or the principal once
/// approved. The key never appears.
pub fn render_enroll(result: &Map<String, Value>, streams: &mut Streams<'_>) -> io::Result<()> {
    if let Some(code) = result.get("pairing_code").and_then(Value::as_str) {
        writeln!(streams.stderr, "{}", pairing_line(code))?;
        return Ok(());
    }
    if let Some(principal) = result.get("principal").and_then(Value::as_object) {
        writeln!(
            streams.stdout,
            "enrolled as {} ({})",
            text(principal, "name"),
            text(principal, "principal_id")
        )?;
    }
    Ok(())
}
