//! Paths that exist only in a debug build, so a person can exercise the runtime before the app's
//! root registration decision exists. Each one appends a signed record that is a human decision
//! the approval channel owns in a release build; none of this compiles into a release build, and
//! none of it runs while the chain is in lockdown.
//!
//! - **Root registration from the command line.** A root named to `overcoil serve` that the
//!   chain does not hold becomes a `root_registration` record.
//! - **The built-in local principal.** A principal named `local` with the `cli` capability set
//!   and every registered root as a writable root is enrolled through a
//!   `client_enrollment` record, with `runs.observe_all` granted through a `capability_grant`
//!   when it is first enrolled, so the developer's terminal reads every run, superseded by another when the registered roots change, so
//!   the CLI can propose command files into the roots `serve` names. It stands in for
//!   `decision.enroll_client` only because the roots it writes into are registered from the
//!   command line, which no enrollment decision can name before they are registered. A person
//!   revokes it like any principal, and it stays revoked. Its key is written to
//!   `<support>/clients/local.json`, a file the client would otherwise write at enrollment. The
//!   key still has to be proven over the socket: a client without the file authenticates
//!   nothing, and a hostile same-user program that reads the file gains no more than it gains
//!   from running the CLI (`spec/protocol/principals.md`, honest limits).
//! - **A flow's run requested in process.** [`crate::serve::Running::request_flow`] requests a
//!   flow's run as an enrolled principal, through the same request transaction and gates as
//!   `run.request` of a flow, so the coordinator's tests drive a flow without a session. No
//!   socket reaches it, and every gate of the flow's run and of each step run still applies: it
//!   starts nothing the chain doesn't approve.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use overcoil_protocol::capabilities;
use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_store::instant;
use overcoil_store::open::Store;
use overcoil_store::policy::{CapabilityGrant, ClientEnrollment, Payload, RootRegistration};
use overcoil_store::runs::PrincipalRow;

use crate::base64;

use crate::catalogue::RegisteredRoot;
use crate::chain::ChainView;
use crate::ids;
use crate::platform;
use crate::serve::{RootConfig, StartError, is_root_name};
use crate::support::Paths;

/// The built-in principal's name.
pub const LOCAL_PRINCIPAL_NAME: &str = "local";

fn random_id(prefix: &str, now_ms: i64) -> io::Result<String> {
    let mut random = [0u8; 10];
    platform::random_bytes(&mut random)?;
    Ok(ids::encode(prefix, now_ms, &random))
}

/// Registers every configured root the chain does not hold, and returns every current root. A
/// name no registration may carry refuses the start.
pub fn ensure_roots(
    store: &mut Store,
    configs: &[RootConfig],
    now_ms: i64,
) -> Result<Vec<RegisteredRoot>, StartError> {
    let store_error = |e: overcoil_store::chain::StoreError| StartError::Store(e.to_string());
    // Every name is checked before any is registered, so a refusal registers nothing.
    if let Some(config) = configs.iter().find(|config| !is_root_name(&config.name)) {
        return Err(StartError::InvalidRootName {
            name: config.name.clone(),
        });
    }
    for config in configs {
        let records = store.records().map_err(store_error)?;
        let existing = ChainView::new(&records)
            .roots()
            .into_iter()
            .find(|root| root.payload.name == config.name);
        let path = fs::canonicalize(&config.path).unwrap_or_else(|_| config.path.clone());
        match existing {
            Some(root) if Path::new(&root.payload.path) == path => {}
            Some(root) => {
                return Err(StartError::RootMismatch {
                    name: config.name.clone(),
                    registered: PathBuf::from(root.payload.path),
                });
            }
            None => {
                let root_id = random_id("root_", now_ms).map_err(|source| StartError::Io {
                    path: PathBuf::from("/dev/urandom"),
                    source,
                })?;
                store
                    .append(
                        Payload::RootRegistration(RootRegistration {
                            name: config.name.clone(),
                            path: path.to_string_lossy().into_owned(),
                            root_id,
                        }),
                        now_ms,
                    )
                    .map_err(store_error)?;
            }
        }
    }
    crate::catalogue::registered_roots(store).map_err(store_error)
}

/// Enrolls the built-in principal when the chain has none, with every registered root writable,
/// supersedes its enrollment when the registered roots changed, keeps its row and its key, and
/// writes its credential file. Returns the principal ID.
pub fn ensure_local_principal(
    store: &mut Store,
    paths: &Paths,
    roots: &[RegisteredRoot],
    now_ms: i64,
) -> Result<String, StartError> {
    let store_error = |e: overcoil_store::chain::StoreError| StartError::Store(e.to_string());
    let io_error = |path: PathBuf| move |source: io::Error| StartError::Io { path, source };
    let records = store.records().map_err(store_error)?;
    let writable_roots: Vec<String> = roots.iter().map(|r| r.root.root_id.clone()).collect();
    let enrolled = records
        .iter()
        .rev()
        .find_map(|record| match &record.payload {
            Payload::ClientEnrollment(enrollment) if enrollment.name == LOCAL_PRINCIPAL_NAME => {
                Some(enrollment.clone())
            }
            _ => None,
        });
    let enrollment = match enrolled {
        Some(enrollment) if enrollment.writable_roots == writable_roots => enrollment,
        Some(earlier) => {
            let enrollment = ClientEnrollment {
                writable_roots,
                ..earlier
            };
            store
                .append(Payload::ClientEnrollment(enrollment.clone()), now_ms)
                .map_err(store_error)?;
            enrollment
        }
        None => {
            let enrollment = ClientEnrollment {
                capabilities: capabilities::proposed(ClientKind::Cli)
                    .map_err(|e| StartError::Store(e.to_string()))?,
                client_kind: ClientKind::Cli,
                enrollment_id: random_id("enr_", now_ms)
                    .map_err(io_error(PathBuf::from("/dev/urandom")))?,
                name: LOCAL_PRINCIPAL_NAME.to_owned(),
                principal_id: random_id("prn_", now_ms)
                    .map_err(io_error(PathBuf::from("/dev/urandom")))?,
                writable_roots,
            };
            store
                .append(Payload::ClientEnrollment(enrollment.clone()), now_ms)
                .map_err(store_error)?;
            // The developer's own terminal reads every run, as the person's would once they
            // allowed it access to every run.
            store
                .append(
                    Payload::CapabilityGrant(CapabilityGrant {
                        capability: Capability::RunsObserveAll,
                        principal_id: enrollment.principal_id.clone(),
                    }),
                    now_ms,
                )
                .map_err(store_error)?;
            enrollment
        }
    };
    let row = match store
        .principal(&enrollment.principal_id)
        .map_err(store_error)?
    {
        Some(row) => row,
        None => {
            let mut key = [0u8; 32];
            platform::random_bytes(&mut key).map_err(io_error(PathBuf::from("/dev/urandom")))?;
            let row = PrincipalRow {
                principal_id: enrollment.principal_id.clone(),
                name: LOCAL_PRINCIPAL_NAME.to_owned(),
                kind: ClientKind::Cli,
                display_name: "Local development client".to_owned(),
                client_version: crate::PRODUCT_VERSION.to_owned(),
                claimed_info_json: "{}".to_owned(),
                key,
                created_at: now_ms,
            };
            store.ensure_principal(&row).map_err(store_error)?;
            row
        }
    };
    let credential = Credential {
        overcoil_credential: CREDENTIAL_VERSION,
        principal_id: row.principal_id.clone(),
        name: LOCAL_PRINCIPAL_NAME.to_owned(),
        key: base64::encode_url(&row.key),
        enrollment_id: enrollment.enrollment_id,
        created_at: instant::to_time(row.created_at),
    };
    match fs::DirBuilder::new().mode(0o700).create(&paths.clients) {
        Ok(()) => {}
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => return Err(io_error(paths.clients.clone())(source)),
    }
    let file = paths.clients.join(format!("{LOCAL_PRINCIPAL_NAME}.json"));
    let temporary = paths
        .clients
        .join(format!(".{LOCAL_PRINCIPAL_NAME}.json.tmp"));
    let bytes = serde_json::to_vec_pretty(&credential)
        .map_err(|e| StartError::Store(format!("credential: {e}")))?;
    {
        use std::io::Write;
        let mut handle = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(io_error(temporary.clone()))?;
        handle
            .write_all(&bytes)
            .map_err(io_error(temporary.clone()))?;
    }
    fs::rename(&temporary, &file).map_err(io_error(file))?;
    Ok(row.principal_id)
}

/// Requests a run of the flow `flow_id` as `principal_id`, with `request_id` keying it as
/// `run.request` keys a request: the run's ID and state, or the refusal before any run was
/// recorded.
pub async fn request_flow(
    shared: &std::sync::Arc<crate::server::Shared>,
    principal_id: &str,
    flow_id: &str,
    inputs: &serde_json::Map<String, serde_json::Value>,
    request_id: &str,
) -> Result<(String, String), Box<overcoil_protocol::envelope::ProtocolError>> {
    let requested = crate::flows::request::request(
        shared,
        &crate::flows::request::Asked {
            principal_id,
            command_id: flow_id,
            supplied: inputs,
            expected_schema_digest: None,
            request_id,
            params_digest: crate::digests::sha256_hex(
                serde_json::json!({"command": flow_id, "inputs": inputs})
                    .to_string()
                    .as_bytes(),
            ),
            offer_id: None,
        },
    )
    .await?;
    Ok((requested.run_id, requested.state))
}
