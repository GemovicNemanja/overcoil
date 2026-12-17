//! `overcoil mcp`: the stdio MCP adapter (`spec/protocol/cli.md`, `spec/mcp/`).
//!
//! The `integrations` crate's server speaks MCP; this module gives it a [`McpBackend`] over the
//! protocol client, as the principal `--client` or `OVERCOIL_CLIENT` names, else `mcp`. The
//! backend connects to the protocol endpoint only. On a first connection, with no credential or
//! one the runtime doesn't know, it draws a key and calls `client.enroll.begin` itself, kind
//! `mcp`, so no tool argument decides an enrollment; the person decides in the app.
//!
//! Stdout carries only MCP messages, one per line. Logs, such as the pairing code, go to stderr.

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Member, named_children};
use overcoil_format::{Document, DocumentCreation, parse_document, parse_document_creation};
use overcoil_integrations::mcp::errors::Unreachable;
use overcoil_integrations::mcp::guidance::{PendingEnrollment, Standing};
use overcoil_integrations::mcp::server::{Backend, CallFailure, Server, ValidateMode};
use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::envelope::{ProtocolError, Response};
use overcoil_protocol::ops::{
    ClientEnrollBeginParams, ClientEnrollBeginResult, ClientKind, ClosingReason,
    EnrollmentProgress, OperationName, Principal, SessionClosing, SessionHelloResult,
};
use overcoil_protocol::starting::{RUNTIME_STARTING, StartingRetry};
use overcoil_runtime::support::Paths;
use overcoil_runtime::{auth, base64, platform};

use crate::client::{
    self, CONNECTION_CLOSED, ClientError, ClientIdentity, Connection, CredentialProblem,
    UnavailableReason,
};
use crate::commands::check;
use crate::{CLI_VERSION, Streams, registry};

/// The hello's refusal when the runtime and this client share no protocol version.
const INCOMPATIBLE_RUNTIME: &str = "incompatible_runtime";

/// How many frames the backend reads after a connection failed, looking for why it closed.
const MAX_TRAILING_EVENTS: usize = 8;
/// How long it waits for each of them.
const TRAILING_READ: std::time::Duration = std::time::Duration::from_secs(1);

/// The principal `overcoil mcp` acts as when neither `--client` nor `OVERCOIL_CLIENT` names one.
pub const DEFAULT_CLIENT: &str = "mcp";

/// Serves MCP on the streams until the client closes stdin, and returns the exit code.
pub fn run(
    support: Result<PathBuf, String>,
    name: String,
    run_context: Option<String>,
    streams: &mut Streams<'_>,
) -> i32 {
    let backend = McpBackend::new(support, name, run_context);
    let mut server = Server::new(backend, CLI_VERSION);
    let mut reader = BufReader::new(&mut *streams.stdin);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(error) => {
                let _ = writeln!(streams.stderr, "overcoil mcp: stdin: {error}");
                return registry::exit_named("internal_error").unwrap_or(1);
            }
        }
        let messages = server.handle_line(&String::from_utf8_lossy(&line));
        for log in server.backend_mut().take_logs() {
            let _ = writeln!(streams.stderr, "overcoil mcp: {log}");
        }
        for message in messages {
            let written = serde_json::to_writer(&mut *streams.stdout, &message)
                .map_err(std::io::Error::other)
                .and_then(|()| streams.stdout.write_all(b"\n"))
                .and_then(|()| streams.stdout.flush());
            if written.is_err() {
                // The client is gone; nothing is left to answer.
                return 0;
            }
        }
    }
}

/// An open session and what it stands on.
struct Live {
    connection: Connection,
    hello: SessionHelloResult,
    /// The principal the runtime authenticated, or none while the session is greeted.
    principal: Option<Principal>,
    operations: Vec<String>,
    /// The credential this client holds, when it holds one.
    credential: Option<Credential>,
    /// The pairing code of the enrollment this process began, until the person decides.
    pending: Option<PendingEnrollment>,
}

/// The protocol side of `overcoil mcp`.
pub struct McpBackend {
    support: Result<PathBuf, String>,
    name: String,
    run_context: Option<String>,
    claims: Map<String, Value>,
    tokio: Option<tokio::runtime::Runtime>,
    live: Option<Live>,
    /// The runtime's refusal of this client, which answers every call from now on.
    closed: Option<Box<ProtocolError>>,
    logs: Vec<String>,
    /// How each connection sends again a request the runtime answers with `runtime_starting`.
    starting_retry: StartingRetry,
}

fn unreachable(reason: UnavailableReason) -> Unreachable {
    match reason {
        UnavailableReason::SocketPathTooLong => Unreachable::SocketPathTooLong,
        UnavailableReason::SocketMissing => Unreachable::SocketMissing,
        UnavailableReason::SocketUntrusted => Unreachable::SocketUntrusted,
        UnavailableReason::ConnectionRefused => Unreachable::ConnectionRefused,
        UnavailableReason::HandshakeTimeout => Unreachable::HandshakeTimeout,
        UnavailableReason::ConnectionClosed => Unreachable::ConnectionClosed,
    }
}

fn internal(incident: &str, message: impl Into<String>) -> CallFailure {
    CallFailure::Internal {
        incident: incident.to_owned(),
        message: message.into(),
    }
}

/// A client failure as the adapter reports it. The runtime's own refusals are carried unchanged.
fn failure(error: ClientError) -> CallFailure {
    match error {
        ClientError::Unavailable(reason) => CallFailure::Unreachable(unreachable(reason)),
        ClientError::Refused(error) => CallFailure::Closed(error),
        ClientError::Protocol(detail) if detail == CONNECTION_CLOSED => {
            CallFailure::Unreachable(Unreachable::ConnectionClosed)
        }
        ClientError::Io(_) => CallFailure::Unreachable(Unreachable::ConnectionClosed),
        other => {
            let error = other.into_error();
            internal(
                error
                    .details
                    .get("incident")
                    .and_then(Value::as_str)
                    .unwrap_or("protocol"),
                error.message,
            )
        }
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
        .unwrap_or(0)
}

/// A claimed string from the MCP client's `clientInfo`, when it fits the protocol's bounds.
fn claim(claims: &Map<String, Value>, key: &str, max: usize) -> Option<String> {
    claims
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty() && value.chars().count() <= max)
        .map(str::to_owned)
}

impl McpBackend {
    pub fn new(
        support: Result<PathBuf, String>,
        name: String,
        run_context: Option<String>,
    ) -> Self {
        let tokio = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok();
        Self {
            support,
            name,
            run_context,
            claims: Map::new(),
            tokio,
            live: None,
            closed: None,
            logs: Vec::new(),
            starting_retry: StartingRetry::SPECIFIED,
        }
    }

    /// Replaces the specified interval and bound for requests the runtime answers with
    /// `runtime_starting`, so a test need not wait the whole bound.
    pub fn set_starting_retry(&mut self, retry: StartingRetry) {
        self.starting_retry = retry;
    }

    /// What the backend logged since the last call, for stderr.
    pub fn take_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    fn identity(&self) -> ClientIdentity {
        ClientIdentity {
            kind: ClientKind::Mcp,
            name: self.name.clone(),
            version: CLI_VERSION.to_owned(),
            run_context: self.run_context.clone(),
        }
    }

    fn paths(&self) -> Result<Paths, CallFailure> {
        match &self.support {
            Ok(support) => Ok(Paths::under(support)),
            Err(reason) => Err(internal(
                "support_directory",
                format!("The support directory couldn't be resolved: {reason}."),
            )),
        }
    }

    /// Runs a protocol conversation on this backend's event loop.
    fn block_on<T>(
        tokio: &Option<tokio::runtime::Runtime>,
        future: impl Future<Output = T>,
    ) -> Result<T, CallFailure> {
        match tokio {
            Some(tokio) => Ok(tokio.block_on(future)),
            None => Err(internal(
                "event_loop",
                "The adapter couldn't start its event loop.",
            )),
        }
    }

    /// The runtime's refusal of authentication or of an enrollment. A runtime still starting
    /// after the connection's bound ends only this attempt: the call answers `runtime_starting`
    /// and the next call connects again. Any other refusal ends this client for good.
    fn refused(&mut self, error: Box<ProtocolError>) -> CallFailure {
        if error.code == RUNTIME_STARTING {
            self.logs
                .push("the runtime is still starting; the next call connects again".to_owned());
            self.live = None;
            return CallFailure::Closed(error);
        }
        self.close(error)
    }

    /// Ends the session for good with the runtime's refusal.
    fn close(&mut self, error: Box<ProtocolError>) -> CallFailure {
        self.logs
            .push(format!("the runtime refused this client: {}", error.code));
        self.live = None;
        self.closed = Some(error.clone());
        CallFailure::Closed(error)
    }

    /// Connects, greets and authenticates, or begins enrolling when there is nothing to
    /// authenticate with.
    fn establish(&mut self) -> Result<(), CallFailure> {
        let paths = self.paths()?;
        let uid = platform::current_uid();
        let identity = self.identity();
        let tokio = &self.tokio;
        let retry = self.starting_retry;
        let connection = Self::block_on(tokio, async {
            let mut connection = Connection::open(&paths.protocol_socket, uid).await?;
            connection.set_starting_retry(retry);
            let hello = connection.hello(&identity).await?;
            Ok::<_, ClientError>((connection, hello))
        })?;
        let (mut connection, hello) = match connection {
            // No common protocol version: nothing changes until an update, so it is final.
            Err(ClientError::Refused(error)) if error.code == INCOMPATIBLE_RUNTIME => {
                return Err(self.close(error));
            }
            // Any other refusal of the hello, such as `shutting_down` or `session_busy`, answers
            // this call, and the next call connects again.
            other => other.map_err(failure)?,
        };
        let greeted = |connection, hello: SessionHelloResult, credential| Live {
            operations: hello.operations.clone(),
            connection,
            hello,
            principal: None,
            credential,
            pending: None,
        };
        let credential = match client::read_credential(&paths.clients, &self.name, uid) {
            Ok(credential) => credential,
            Err(ClientError::Credential {
                problem: CredentialProblem::NoCredential,
                ..
            }) => {
                let live = greeted(connection, hello, None);
                return self.enroll(live, &paths);
            }
            Err(error) => return Err(self.close(error.into_error())),
        };
        let authenticated = Self::block_on(tokio, connection.authenticate(&credential, &hello))?;
        match authenticated {
            Ok(authenticated) => {
                self.live = Some(Live {
                    connection,
                    hello,
                    principal: Some(authenticated.principal),
                    operations: authenticated.operations,
                    credential: Some(credential),
                    pending: None,
                });
                Ok(())
            }
            Err(ClientError::Refused(error)) => match error.code.as_str() {
                "client_not_enrolled" => {
                    let live = greeted(connection, hello, None);
                    self.enroll(live, &paths)
                }
                // The person hasn't decided, or the runtime serves only its status: the session
                // stays greeted and offers what a greeted session may call.
                "enrollment_pending" | "integrity_lockdown" => {
                    self.live = Some(greeted(connection, hello, Some(credential)));
                    Ok(())
                }
                "enrollment_rejected" | "enrollment_expired" => {
                    client::remove_credential(
                        &paths.clients,
                        &self.name,
                        &credential.principal_id,
                        uid,
                    );
                    Err(self.close(error))
                }
                _ => Err(self.refused(error)),
            },
            Err(other) => Err(failure(other)),
        }
    }

    /// `client.enroll.begin` with a key this process draws, then the credential file, written as
    /// soon as the result arrives. The key appears nowhere else.
    fn enroll(&mut self, mut live: Live, paths: &Paths) -> Result<(), CallFailure> {
        let mut key = [0u8; 32];
        platform::random_bytes(&mut key)
            .map_err(|error| internal("enroll", format!("No random bytes for a key: {error}.")))?;
        let params = ClientEnrollBeginParams {
            name: self.name.clone(),
            kind: ClientKind::Mcp,
            display_name: claim(&self.claims, "title", 80)
                .or_else(|| claim(&self.claims, "name", 80))
                .unwrap_or_else(|| self.name.clone()),
            client_version: claim(&self.claims, "version", 64)
                .unwrap_or_else(|| CLI_VERSION.to_owned()),
            claimed_info: self.claims.clone(),
            key: base64::encode_url(&key),
        };
        let params = client::to_map(&params).map_err(failure)?;
        let response = Self::block_on(
            &self.tokio,
            live.connection
                .call(OperationName::ClientEnrollBegin.as_str(), params, None),
        )?;
        let begun: ClientEnrollBeginResult = match response {
            Ok(response) => client::typed(response.result.unwrap_or_default()).map_err(failure)?,
            Err(ClientError::Refused(error)) => return Err(self.refused(error)),
            Err(other) => return Err(failure(other)),
        };
        let credential = Credential {
            overcoil_credential: CREDENTIAL_VERSION,
            principal_id: begun.principal_id.clone(),
            name: self.name.clone(),
            key: base64::encode_url(&key),
            enrollment_id: begun.enrollment_id.clone(),
            created_at: overcoil_protocol::time::to_time(now_ms()),
        };
        client::write_credential(&paths.clients, &credential).map_err(|error| {
            internal(
                "enroll",
                format!(
                    "The credential file for {} could not be written: {error}.",
                    self.name
                ),
            )
        })?;
        self.logs.push(format!(
            "pairing code {}: check that Overcoil shows the same code, then approve there",
            begun.pairing_code
        ));
        live.credential = Some(credential);
        live.pending = Some(PendingEnrollment {
            pairing_code: begun.pairing_code,
            expires_at: begun.expires_at,
        });
        self.live = Some(live);
        Ok(())
    }

    /// Fills what `client.enroll.status` needs from the credential: the enrollment, the
    /// principal and a proof over this session's challenge. No agent argument supplies them.
    fn supply_enrollment(live: &Live, params: &mut Map<String, Value>) -> Result<(), CallFailure> {
        let Some(credential) = &live.credential else {
            return Err(internal(
                "enrollment",
                "This client holds no enrollment to report on.",
            ));
        };
        let key: [u8; 32] = base64::decode_url(&credential.key)
            .and_then(|key| key.try_into().ok())
            .ok_or_else(|| internal("enrollment", "The credential's key is unreadable."))?;
        let challenge = live
            .hello
            .challenge
            .as_deref()
            .and_then(base64::decode_url)
            .ok_or_else(|| internal("enrollment", "The session carried no challenge."))?;
        let proof = auth::proof(
            &key,
            &live.hello.session_id,
            &credential.principal_id,
            &challenge,
        );
        params.insert("enrollment_id".to_owned(), json!(credential.enrollment_id));
        params.insert("principal_id".to_owned(), json!(credential.principal_id));
        params.insert("proof".to_owned(), json!(proof));
        Ok(())
    }

    /// After a status the person decided: authenticate once approved, and once rejected or
    /// expired delete the credential and answer every later call with that end.
    fn after_status(&mut self, response: &Response) {
        let state = response
            .result
            .as_ref()
            .and_then(|result| result.get("state"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let paths = self.paths().ok();
        let Some(live) = self.live.as_mut() else {
            return;
        };
        if state == EnrollmentProgress::Approved.as_str() {
            let Some(credential) = live.credential.clone() else {
                return;
            };
            let hello = live.hello.clone();
            let authenticated = match &self.tokio {
                Some(tokio) => tokio.block_on(live.connection.authenticate(&credential, &hello)),
                None => return,
            };
            match authenticated {
                Ok(authenticated) => {
                    live.principal = Some(authenticated.principal);
                    live.operations = authenticated.operations;
                    live.pending = None;
                }
                Err(error) => self
                    .logs
                    .push(format!("authenticating after approval: {error}")),
            }
        } else if state == EnrollmentProgress::Rejected.as_str()
            || state == EnrollmentProgress::Expired.as_str()
        {
            if let (Some(paths), Some(credential)) = (&paths, &live.credential) {
                client::remove_credential(
                    &paths.clients,
                    &self.name,
                    &credential.principal_id,
                    platform::current_uid(),
                );
            }
            let note = response
                .result
                .as_ref()
                .and_then(|result| result.get("note"))
                .and_then(Value::as_str);
            let error = if state == EnrollmentProgress::Rejected.as_str() {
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
            };
            self.close(error);
        }
    }

    /// Why the connection ended under a call: a revocation ends this client for good; anything
    /// else leaves the next call to connect again.
    fn ended(&mut self, error: ClientError) -> CallFailure {
        // The runtime says why before it closes a session, so what it sent is read to the end.
        if let (Some(live), Some(tokio)) = (self.live.as_mut(), &self.tokio) {
            let connection = &mut live.connection;
            let mut received = std::mem::take(&mut connection.events);
            for _ in 0..MAX_TRAILING_EVENTS {
                let next = tokio.block_on(async {
                    tokio::time::timeout(TRAILING_READ, connection.next_event()).await
                });
                match next {
                    Ok(Ok(Some(event))) => received.push(event),
                    _ => break,
                }
            }
            connection.events = received;
        }
        let revoked = self.live.as_ref().is_some_and(|live| {
            live.connection.events.iter().any(|event| {
                event.event == "session.closing"
                    && serde_json::from_value::<SessionClosing>(Value::Object(event.data.clone()))
                        .is_ok_and(|closing| closing.reason == ClosingReason::ClientRevoked)
            })
        });
        if revoked {
            return self.close(registry::simple(
                "client_revoked",
                "The person revoked this client in Overcoil.",
            ));
        }
        let failure = failure(error);
        if matches!(failure, CallFailure::Unreachable(_)) {
            self.live = None;
        }
        failure
    }
}

impl Backend for McpBackend {
    fn open(&mut self, client_info: &Map<String, Value>) {
        self.claims = client_info.clone();
        if let Err(CallFailure::Unreachable(reason)) = self.establish() {
            self.logs
                .push(format!("the runtime can't be reached: {}", reason.as_str()));
        }
    }

    fn connect(&mut self) -> Result<(), CallFailure> {
        if let Some(error) = &self.closed {
            return Err(CallFailure::Closed(error.clone()));
        }
        if self.live.is_some() {
            return Ok(());
        }
        self.establish()
    }

    fn standing(&self) -> Option<Standing> {
        let live = self.live.as_ref()?;
        Some(Standing {
            principal: live
                .principal
                .as_ref()
                .and_then(|principal| serde_json::to_value(principal).ok()),
            operations: live.operations.clone(),
            enrollment: live.pending.clone(),
        })
    }

    fn call(
        &mut self,
        op: &str,
        mut params: Map<String, Value>,
        request_id: Option<&str>,
    ) -> Result<Response, CallFailure> {
        self.connect()?;
        let Some(live) = self.live.as_mut() else {
            return Err(CallFailure::Unreachable(Unreachable::ConnectionClosed));
        };
        let status = op == OperationName::ClientEnrollStatus.as_str();
        if status {
            Self::supply_enrollment(live, &mut params)?;
        }
        let request_id = request_id.map(str::to_owned);
        let response = Self::block_on(
            &self.tokio,
            live.connection.call_raw(op, params, request_id.as_ref()),
        )?;
        match response {
            Ok(response) => {
                if status && response.ok {
                    self.after_status(&response);
                }
                Ok(response)
            }
            Err(error) => Err(self.ended(error)),
        }
    }

    fn validate(
        &mut self,
        content: &str,
        source: &str,
        mode: ValidateMode,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let beside = self.beside(content.as_bytes(), mode);
        match mode {
            ValidateMode::File => check::format_result_beside(source, content.as_bytes(), &beside),
            ValidateMode::Create => {
                check::creation_result_beside(source, content.as_bytes(), &beside)
            }
        }
    }
}

/// The most catalogue files `command_validate` reads to compose one flow: the 64 steps and
/// services a flow may hold, at each of the levels a chain of sub-flows may nest.
const MAX_CHILDREN_READ: usize = 64 * 4;

impl McpBackend {
    /// What the open session lets `command_validate` read beside the content
    /// (`spec/mcp/tools.md`): for a flow, the current file of each command it names, and of the
    /// commands its sub-flows name, through `command.source`; and the slots the runtime holds,
    /// through `secret.list`. Without a session, or without the operation, nothing: the content
    /// is judged alone. A read that fails leaves that file out, so its child stays unresolved.
    fn beside(&mut self, content: &[u8], mode: ValidateMode) -> check::Beside {
        let operations = match &self.live {
            Some(live) if live.principal.is_some() => live.operations.clone(),
            _ => return check::Beside::default(),
        };
        let offers = |op: OperationName| operations.iter().any(|known| known == op.as_str());
        let mut beside = check::Beside::default();
        if offers(OperationName::CommandSource) {
            let document = match mode {
                ValidateMode::File => parse_document(content).document,
                ValidateMode::Create => {
                    match parse_document_creation(content, check::PLACEHOLDER_ID) {
                        DocumentCreation::Parsed { parsed, .. } => parsed.document,
                        DocumentCreation::IdPresent => None,
                    }
                }
            };
            let mut pending: Vec<String> = match &document {
                Some(Document::V2(flow)) => named_children(flow),
                _ => Vec::new(),
            };
            let mut read: Vec<String> = Vec::new();
            while let Some(id) = pending.pop() {
                if read.contains(&id) || read.len() >= MAX_CHILDREN_READ {
                    continue;
                }
                read.push(id.clone());
                let Some(member) = self.catalogue_file(&id) else {
                    continue;
                };
                if let Some(flow) = member.flow() {
                    pending.extend(named_children(flow));
                }
                beside.others.push(member);
            }
        }
        if offers(OperationName::SecretList) {
            beside.slots = self.saved_slots();
        }
        beside
    }

    /// The current file of the command `id` names, as the catalogue holds it, when it is valid.
    fn catalogue_file(&mut self, id: &str) -> Option<Member> {
        let response = self
            .call(
                OperationName::CommandSource.as_str(),
                json!({"command": id}).as_object()?.clone(),
                None,
            )
            .ok()?;
        let result = response.result.filter(|_| response.ok)?;
        let text = result.get("content")?.as_str()?;
        let bytes = match result.get("encoding")?.as_str()? {
            "utf8" => text.as_bytes().to_vec(),
            _ => base64::decode_standard(text)?,
        };
        let source = result.get("source")?;
        Some(Member {
            root: source.get("root")?.as_str()?.to_owned(),
            path: source.get("path")?.as_str()?.to_owned(),
            document: parse_document(&bytes).document?,
        })
    }

    /// The names of the slots the runtime holds, every page of `secret.list`; none when a page
    /// can't be read, so no slot is reported missing on a guess.
    fn saved_slots(&mut self) -> Option<BTreeSet<String>> {
        let mut slots = BTreeSet::new();
        let mut cursor = Value::Null;
        loop {
            let params = json!({"page": {"limit": 200, "cursor": cursor}});
            let response = self
                .call(
                    OperationName::SecretList.as_str(),
                    params.as_object()?.clone(),
                    None,
                )
                .ok()?;
            let result = response.result.filter(|_| response.ok)?;
            for item in result.get("items")?.as_array()? {
                slots.insert(item.get("slot")?.as_str()?.to_owned());
            }
            match result.get("next_cursor") {
                Some(Value::String(next)) => cursor = Value::String(next.clone()),
                _ => return Some(slots),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use overcoil_protocol::frame;

    use super::*;

    /// What a fake runtime answers one request: the connection's number, then the request.
    type Answer = dyn Fn(usize, &Map<String, Value>) -> Value + Send + Sync;

    /// A disposable support directory whose socket path fits the address limit.
    struct Support(PathBuf);

    impl Support {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("ocm{}-{name}", std::process::id() % 100_000));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(path.join("run"))
                .unwrap();
            Self(path)
        }

        fn paths(&self) -> Paths {
            Paths::under(&self.0)
        }
    }

    impl Drop for Support {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The response of the protocol example `name`, answering `request`.
    fn example(name: &str, request: &Map<String, Value>) -> Value {
        let examples = overcoil_fixtures::Manifest::load("protocol", "examples").unwrap();
        let case = examples
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        let mut response = case.expected().unwrap()["response"].clone();
        response["id"] = request["id"].clone();
        response
    }

    fn refusal(request: &Map<String, Value>, code: &str) -> Value {
        json!({"protocol": 1, "type": "response", "id": request["id"], "ok": false,
            "error": {"code": code, "message": "Refused.", "field": null, "spans": [],
                "diagnostics": [], "retryable": code == RUNTIME_STARTING, "next_step": null,
                "details": {}}})
    }

    fn read_request(stream: &mut UnixStream) -> Option<Map<String, Value>> {
        let mut prefix = [0u8; 4];
        stream.read_exact(&mut prefix).ok()?;
        let mut payload = vec![0u8; u32::from_be_bytes(prefix) as usize];
        stream.read_exact(&mut payload).ok()?;
        frame::payload_object(&payload).ok()
    }

    /// A fake runtime on the support directory's protocol socket, answering every connection
    /// until the test ends. It records each connection's operations.
    fn fake_runtime(support: &Support, answer: Box<Answer>) -> Arc<Mutex<Vec<Vec<String>>>> {
        let listener = UnixListener::bind(support.paths().protocol_socket).unwrap();
        let seen = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
        let record = Arc::clone(&seen);
        std::thread::spawn(move || {
            for (connection, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { return };
                record.lock().unwrap().push(Vec::new());
                while let Some(request) = read_request(&mut stream) {
                    let op = request["op"].as_str().unwrap_or_default().to_owned();
                    record.lock().unwrap()[connection].push(op);
                    let reply = answer(connection, &request);
                    let bytes = frame::encode(reply.to_string().as_bytes()).unwrap();
                    if stream.write_all(&bytes).is_err() {
                        break;
                    }
                }
            }
        });
        seen
    }

    /// A bound no test reaches, so a count of attempts never races the clock.
    const WITHIN_BOUND: StartingRetry = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::from_secs(60),
    };

    /// A bound the first refusal already passes, since no wait fits in it. What the bound allows
    /// in between is `StartingRetry::allows`, tested without a clock in the protocol crate.
    const PAST_BOUND: StartingRetry = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::ZERO,
    };

    /// A backend whose connections are already past the bound when the runtime is starting.
    fn backend(support: &Support) -> McpBackend {
        let mut backend = McpBackend::new(Ok(support.0.clone()), "agent".to_owned(), None);
        backend.set_starting_retry(PAST_BOUND);
        backend
    }

    fn write_credential(support: &Support) {
        let credential = Credential {
            overcoil_credential: CREDENTIAL_VERSION,
            principal_id: "prn_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            name: "agent".to_owned(),
            // A fixture key that protects nothing.
            key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
            enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            created_at: "2026-09-27T00:00:00Z".to_owned(),
        };
        client::write_credential(&support.paths().clients, &credential).unwrap();
    }

    fn refused_with(outcome: Result<Response, CallFailure>, code: &str) {
        match outcome {
            Err(CallFailure::Closed(error)) => assert_eq!(error.code, code),
            other => panic!("expected {code}, got {other:?}"),
        }
    }

    fn ops(seen: &Arc<Mutex<Vec<Vec<String>>>>) -> Vec<Vec<String>> {
        seen.lock().unwrap().clone()
    }

    /// Authentication still refused with `runtime_starting` after the bound answers the call with
    /// it, and the next call connects again instead of the adapter closing for good.
    #[test]
    fn a_runtime_still_starting_after_the_bound_is_connected_to_again() {
        let support = Support::new("auth");
        write_credential(&support);
        // The third connection's first two authentications are refused too, and the third served.
        let third = std::sync::atomic::AtomicUsize::new(0);
        let seen = fake_runtime(
            &support,
            Box::new(move |connection, request| match request["op"].as_str() {
                Some("session.hello") => example("session-hello", request),
                Some("session.authenticate") if connection < 2 => {
                    refusal(request, RUNTIME_STARTING)
                }
                Some("session.authenticate")
                    if third.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 =>
                {
                    refusal(request, RUNTIME_STARTING)
                }
                Some("session.authenticate") => example("session-authenticate", request),
                _ => example("command-list", request),
            }),
        );
        let mut backend = backend(&support);
        backend.open(&Map::new());
        assert!(backend.live.is_none() && backend.closed.is_none());
        refused_with(
            backend.call("command.list", Map::new(), None),
            RUNTIME_STARTING,
        );
        assert!(backend.closed.is_none());
        // Within the bound, the connection sends authentication again until it is served.
        backend.set_starting_retry(WITHIN_BOUND);
        let listed = backend.call("command.list", Map::new(), None).unwrap();
        assert!(listed.ok, "{listed:?}");
        let seen = ops(&seen);
        assert_eq!(seen.len(), 3, "{seen:?}");
        for connection in &seen[..2] {
            assert_eq!(connection, &["session.hello", "session.authenticate"]);
        }
        assert_eq!(
            seen[2],
            [
                "session.hello",
                "session.authenticate",
                "session.authenticate",
                "session.authenticate",
                "command.list"
            ]
        );
        assert!(
            backend
                .take_logs()
                .iter()
                .any(|log| log.contains("still starting"))
        );
    }

    /// An enrollment the runtime couldn't begin while starting is begun on the next call.
    #[test]
    fn an_enrollment_refused_while_starting_is_begun_on_the_next_call() {
        let support = Support::new("enroll");
        let seen = fake_runtime(
            &support,
            Box::new(|connection, request| match request["op"].as_str() {
                Some("session.hello") => example("session-hello", request),
                Some("client.enroll.begin") if connection == 0 => {
                    refusal(request, RUNTIME_STARTING)
                }
                Some("client.enroll.begin") => example("client-enroll-begin", request),
                _ => example("runtime-status", request),
            }),
        );
        let mut backend = backend(&support);
        backend.open(&Map::new());
        assert!(backend.closed.is_none());
        let status = backend.call("runtime.status", Map::new(), None).unwrap();
        assert!(status.ok, "{status:?}");
        assert!(backend.standing().unwrap().enrollment.is_some());
        let seen = ops(&seen);
        assert_eq!(seen.len(), 2, "{seen:?}");
        assert_eq!(
            seen[1],
            ["session.hello", "client.enroll.begin", "runtime.status"]
        );
    }

    /// A hello refused for want of a common protocol version ends this client for good: every
    /// later call answers it and nothing connects again.
    #[test]
    fn a_hello_refused_as_incompatible_is_final() {
        let support = Support::new("incompatible");
        write_credential(&support);
        let seen = fake_runtime(
            &support,
            Box::new(|_, request| refusal(request, "incompatible_runtime")),
        );
        let mut backend = backend(&support);
        backend.open(&Map::new());
        refused_with(
            backend.call("command.list", Map::new(), None),
            "incompatible_runtime",
        );
        refused_with(
            backend.call("command.list", Map::new(), None),
            "incompatible_runtime",
        );
        assert_eq!(ops(&seen), [vec!["session.hello"]]);
    }

    /// A hello refused while the runtime shuts down answers the call, and the next call
    /// connects again.
    #[test]
    fn a_hello_refused_while_shutting_down_is_connected_to_again() {
        let support = Support::new("shutdown");
        write_credential(&support);
        let seen = fake_runtime(
            &support,
            Box::new(|connection, request| match request["op"].as_str() {
                Some("session.hello") if connection < 2 => refusal(request, "shutting_down"),
                Some("session.hello") => example("session-hello", request),
                Some("session.authenticate") => example("session-authenticate", request),
                _ => example("command-list", request),
            }),
        );
        let mut backend = backend(&support);
        backend.open(&Map::new());
        refused_with(
            backend.call("command.list", Map::new(), None),
            "shutting_down",
        );
        assert!(backend.closed.is_none());
        let listed = backend.call("command.list", Map::new(), None).unwrap();
        assert!(listed.ok, "{listed:?}");
        assert_eq!(
            ops(&seen),
            [
                vec!["session.hello"],
                vec!["session.hello"],
                vec!["session.hello", "session.authenticate", "command.list"]
            ]
        );
    }

    /// Any other refusal of authentication still ends this client for good: every later call
    /// answers it and nothing connects again.
    #[test]
    fn another_refusal_of_authentication_stays_final() {
        let support = Support::new("final");
        write_credential(&support);
        let seen = fake_runtime(
            &support,
            Box::new(|_, request| match request["op"].as_str() {
                Some("session.hello") => example("session-hello", request),
                _ => refusal(request, "client_revoked"),
            }),
        );
        let mut backend = backend(&support);
        backend.open(&Map::new());
        refused_with(
            backend.call("command.list", Map::new(), None),
            "client_revoked",
        );
        refused_with(
            backend.call("command.list", Map::new(), None),
            "client_revoked",
        );
        assert_eq!(ops(&seen), [vec!["session.hello", "session.authenticate"]]);
    }
}
