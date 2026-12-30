//! A person's decisions about roots and about the helper's notifications, on the approval
//! endpoint (`spec/policy/decisions.md`, roots and notifications): `decision.register_root`
//! registers a folder, with presence, creating it when asked and writing the shipped example
//! into it when asked; `decision.remove_root` stops reading one; `decision.request_notifications`
//! starts the one request for the helper's notifications. The roots and the catalogue the
//! runtime serves follow each registration and removal.

use std::fs;
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_protocol::decisions::{
    DecisionRegisterRootParams, DecisionRegisterRootResult, DecisionRemoveRootParams,
    DecisionRemoveRootResult, DecisionRequestNotificationsParams,
    DecisionRequestNotificationsResult, RootDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::ClientRequestKind;
use overcoil_protocol::ops::{Notifications, RootEntry, RootState};
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Payload, PayloadKind, Revocation, RevocationSubject, RootRegistration,
};

use overcoil_catalogue::Availability;

use crate::catalogue::{self, RegisteredRoot};
use crate::chain::ChainView;
use crate::decisions::{checked_presence, internal, invalidate_after, to_map};
use crate::error;
use crate::ids;
use crate::notifications::NotificationState;
use crate::ops::parse_params;
use crate::platform;
use crate::presence;
use crate::serve::is_root_name;
use crate::server::Shared;

/// The shipped example command (`spec/format/first-run-example.md`), written with a new command
/// ID in place of the one it carries.
const EXAMPLE: &str = include_str!("../../../spec/format/first-run-example.md");

/// The example's file name inside the root.
pub const EXAMPLE_FILE: &str = "print-message.md";

/// The ID the shipped file carries, which a written copy never keeps.
const EXAMPLE_ID: &str = "8730cfc7-f70a-4e48-b37f-bff7d321c5e0";

fn store_error(error: StoreError) -> Box<ProtocolError> {
    internal(error.to_string())
}

fn invalid(pointer: &str, message: &str, reason: Option<&str>) -> Box<ProtocolError> {
    error::error(
        "invalid_params",
        message,
        Some(pointer),
        match reason {
            Some(reason) => json!({"reason": reason}),
            None => json!({}),
        },
    )
}

/// A fresh root ID.
pub(crate) fn new_root_id(now: i64) -> Result<String, Box<ProtocolError>> {
    let mut random = [0u8; 10];
    platform::random_bytes(&mut random).map_err(|e| internal(e.to_string()))?;
    Ok(ids::encode("root_", now, &random))
}

/// Where a registration would put the root: the folder's canonical path, and whether it has to
/// be created. `base` is the pointer of the decision in the request.
fn resolve(
    decision: &RootDecision,
    base: &str,
    support: &Path,
    current: &[RegisteredRoot],
) -> Result<(PathBuf, bool), Box<ProtocolError>> {
    if !is_root_name(&decision.name) {
        return Err(invalid(
            &format!("{base}/name"),
            "A root\u{2019}s name has 1 to 128 characters and no '/'.",
            None,
        ));
    }
    let requested = Path::new(&decision.path);
    let plain = requested.is_absolute()
        && requested
            .components()
            .all(|component| matches!(component, Component::RootDir | Component::Normal(_)));
    if !plain {
        return Err(invalid(
            &format!("{base}/path"),
            "A root\u{2019}s path is absolute, with no '.' or '..' part.",
            None,
        ));
    }
    let path_pointer = format!("{base}/path");
    let (canonical, create) = match fs::symlink_metadata(requested) {
        Ok(_) => {
            let canonical = fs::canonicalize(requested).map_err(|e| internal(e.to_string()))?;
            if !canonical.is_dir() {
                return Err(invalid(
                    &path_pointer,
                    "The path names something that is not a folder.",
                    Some("not_a_folder"),
                ));
            }
            (canonical, false)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let parent = requested.parent().filter(|parent| parent.is_dir());
            let (Some(parent), Some(leaf), true) = (parent, requested.file_name(), decision.create)
            else {
                return Err(invalid(
                    &path_pointer,
                    "The folder does not exist, and the decision does not create it, or the folder it would go in does not exist.",
                    Some("folder_missing"),
                ));
            };
            let parent = fs::canonicalize(parent).map_err(|e| internal(e.to_string()))?;
            (parent.join(leaf), true)
        }
        Err(error) => return Err(internal(error.to_string())),
    };
    let overlaps = |other: &Path| canonical.starts_with(other) || other.starts_with(&canonical);
    // The support folder is compared as the file system names it, through any link on its way.
    let support = fs::canonicalize(support).unwrap_or_else(|_| support.to_path_buf());
    if overlaps(&support) {
        return Err(invalid(
            &path_pointer,
            "The folder is inside Overcoil\u{2019}s own support folder, or holds it.",
            Some("root_overlaps"),
        ));
    }
    if let Some(other) = current.iter().find(|root| overlaps(&root.root.path)) {
        return Err(error::error(
            "invalid_params",
            format!(
                "The folder is the root {}, inside it, or holds it; roots never overlap.",
                other.root.name
            ),
            Some(&path_pointer),
            json!({"reason": "root_overlaps"}),
        ));
    }
    if current.iter().any(|root| root.root.name == decision.name) {
        return Err(error::error(
            "already_exists",
            "A registered root already has that name.",
            Some(&format!("{base}/name")),
            json!({"revision": null}),
        ));
    }
    Ok((canonical, create))
}

/// A registration's root checked as `decision.register_root` checks it against the current
/// chain, without drawing a root ID: what a client's request for one is checked by.
pub(crate) fn check_root(
    store: &Store,
    support: &Path,
    decision: &RootDecision,
    base: &str,
) -> Result<(), Box<ProtocolError>> {
    let current = catalogue::registered_roots(store).map_err(store_error)?;
    resolve(decision, base, support, &current).map(drop)
}

/// The record a registration appends, checked against the current chain.
pub(crate) fn build_registration(
    store: &Store,
    support: &Path,
    decision: &RootDecision,
    base: &str,
    root_id: &str,
) -> Result<(RootRegistration, bool), Box<ProtocolError>> {
    let current = catalogue::registered_roots(store).map_err(store_error)?;
    let (canonical, create) = resolve(decision, base, support, &current)?;
    let path = canonical
        .to_str()
        .ok_or_else(|| {
            invalid(
                &format!("{base}/path"),
                "A root\u{2019}s path is UTF-8.",
                None,
            )
        })?
        .to_owned();
    Ok((
        RootRegistration {
            name: decision.name.clone(),
            path,
            root_id: root_id.to_owned(),
        },
        create,
    ))
}

/// `decision.register_root`: the folder created when asked and absent, the registration
/// appended with its presence assertion checked and its challenge consumed, the example written
/// when asked, and the roots and catalogue served again.
pub async fn register(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRegisterRootParams = parse_params(params)?;
    let answering = crate::requests::Answering::named(
        params.request_id.clone(),
        ClientRequestKind::RegisterRoot,
        &params.decision,
    )?;
    if !ids::is_id(&params.root_id, "root_") {
        return Err(invalid(
            "/params/root_id",
            "The root ID is the one the challenge\u{2019}s payload named.",
            None,
        ));
    }
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let support = shared.paths.support.clone();
    let (record, fingerprint, registration, created) = shared
        .with_store(move |store| {
            if let Some(answering) = &answering {
                answering.check(store, now)?;
            }
            let records = store.records().map_err(store_error)?;
            let used = records.iter().any(|record| {
                matches!(&record.payload, Payload::RootRegistration(root)
                    if root.root_id == params.root_id)
            });
            if used {
                return Err(invalid(
                    "/params/root_id",
                    "That root ID was registered before; a registration draws a new one.",
                    None,
                ));
            }
            let (registration, create) = build_registration(
                store,
                &support,
                &params.decision,
                "/params/decision",
                &params.root_id,
            )?;
            let payload = Payload::RootRegistration(registration.clone());
            let fingerprint = presence::decision_fingerprint(&payload);
            let required = presence::requires_presence(PayloadKind::RootRegistration, false)
                && crate::presence_settings::asked(
                    store,
                    overcoil_protocol::presence::PresenceDecision::AddFolder,
                )?;
            let challenge = checked_presence(
                &owner,
                store,
                required,
                params.presence.as_ref(),
                &fingerprint,
                now,
            )?;
            // The folder is made before the append, so a registration never names a folder
            // that failed to appear; a folder made for a registration that then fails stays,
            // empty, and nothing reads it.
            if create {
                fs::create_dir(&registration.path).map_err(|error| {
                    error::error(
                        "invalid_params",
                        format!("The folder could not be created: {error}"),
                        Some("/params/decision/path"),
                        json!({"reason": "folder_missing"}),
                    )
                })?;
            }
            let request_id = answering
                .as_ref()
                .map(|answering| answering.request_id.as_str());
            let record = store
                .append_answering(vec![payload], &[], request_id, challenge.as_deref(), now)
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            // A root registration changes what a pending confirmation's basis names
            // (`spec/policy/dispatch.md`).
            invalidate_after(&owner, store, now);
            Ok::<_, Box<ProtocolError>>((record, fingerprint, registration, create))
        })
        .await
        .map_err(internal)??;
    let (example, settings_file) = after_registration(
        shared,
        Path::new(&registration.path),
        params.example,
        params.settings_file,
    )
    .await;
    let root = entry_of(shared, &registration.root_id, &record.recorded_at);
    to_map(&DecisionRegisterRootResult {
        seq: record.seq,
        recorded_at: record.recorded_at,
        root,
        created,
        example,
        settings_file,
        decision_fingerprint: fingerprint,
    })
}

/// What a committed registration does next, `decision.register_root`'s and `decision.setup`'s
/// alike: the example written into the root when asked, the settings file written when asked,
/// and the roots and catalogue served again. Answers the example's path inside the root and the
/// settings file's path, each none when nothing was written.
pub(crate) async fn after_registration(
    shared: &Arc<Shared>,
    root: &Path,
    example: bool,
    settings_file: bool,
) -> (Option<String>, Option<String>) {
    let example = if example { write_example(root) } else { None };
    let settings_file = if settings_file {
        write_settings_file(shared).await
    } else {
        None
    };
    serve_roots(shared).await;
    (example, settings_file)
}

/// The root as `root.list` lists it to the app, once its registration is served.
pub(crate) fn listed_entry(shared: &Shared, root_id: &str, recorded_at: &str) -> RootEntry {
    entry_of(shared, root_id, recorded_at)
}

/// Writes the settings file with its defaults when nothing is at its path, and reads it, so the
/// runtime holds what it wrote (`spec/storage/settings-file.md`, writes). The registration is
/// already committed, so a write that fails is reported and leaves the root registered; none for
/// a runtime that reads no settings file.
async fn write_settings_file(shared: &Arc<Shared>) -> Option<String> {
    let path = shared.settings.path()?.to_path_buf();
    let target = path.clone();
    let written =
        tokio::task::spawn_blocking(move || crate::settings_file::write_new(&target)).await;
    match written {
        Ok(Ok(true)) => {
            crate::settings_file::reload(shared).await;
            Some(path.to_string_lossy().into_owned())
        }
        Ok(Ok(false)) => None,
        Ok(Err(error)) => {
            eprintln!("overcoil-runtime: the settings file was not written: {error}");
            None
        }
        Err(error) => {
            eprintln!("overcoil-runtime: the settings file was not written: {error}");
            None
        }
    }
}

/// Writes the shipped example into the root under [`EXAMPLE_FILE`] with a new command ID,
/// unless a file of that name is there. The registration is already committed, so a write that
/// fails is reported and leaves the root without the example.
fn write_example(root: &Path) -> Option<String> {
    let mut random = [0u8; 16];
    if let Err(error) = platform::random_bytes(&mut random) {
        eprintln!("overcoil-runtime: the example was not written: {error}");
        return None;
    }
    let bytes = example_bytes(&ids::command_id(&random));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(root.join(EXAMPLE_FILE))
        .and_then(|mut file| io::Write::write_all(&mut file, bytes.as_bytes()));
    match written {
        Ok(()) => Some(EXAMPLE_FILE.to_owned()),
        Err(error) => {
            eprintln!("overcoil-runtime: the example was not written: {error}");
            None
        }
    }
}

/// The shipped example carrying `command_id`.
pub fn example_bytes(command_id: &str) -> String {
    EXAMPLE.replacen(EXAMPLE_ID, command_id, 1)
}

/// `decision.remove_root`: a revocation of the root's registration, with no presence. The
/// folder and its files stay; the roots and the catalogue are served again without it.
pub async fn remove(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionRemoveRootParams = parse_params(params)?;
    let now = shared.now_ms();
    let root_id = params.root_id.clone();
    let presence = params.presence.clone();
    let owner = Arc::clone(shared);
    let record = shared
        .with_store(move |store| {
            let records = store.records().map_err(store_error)?;
            if ChainView::new(&records).root(&root_id).is_none() {
                return Err(error::error(
                    "not_found",
                    "No registered root has that ID.",
                    Some("/params/root_id"),
                    json!({"resource": "root"}),
                ));
            }
            let fingerprint = presence::asked_fingerprint(
                "remove_root",
                &overcoil_protocol::decisions::RemoveRootDecision {
                    root_id: root_id.clone(),
                },
            );
            let challenge = crate::presence_settings::checked_when_asked(
                &owner,
                store,
                overcoil_protocol::presence::PresenceDecision::RemoveFolder,
                presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_decision(
                    vec![Payload::Revocation(Revocation {
                        capability: None,
                        command_id: None,
                        generation: None,
                        output_folder_id: None,
                        principal_id: None,
                        root_id: Some(root_id),
                        running_flows: None,
                        schedule_id: None,
                        subject: RevocationSubject::RootRegistration,
                    })],
                    &[],
                    challenge.as_deref(),
                    now,
                )
                .map_err(store_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            invalidate_after(&owner, store, now);
            Ok(record)
        })
        .await
        .map_err(internal)??;
    serve_roots(shared).await;
    to_map(&DecisionRemoveRootResult {
        seq: record.seq,
        recorded_at: record.recorded_at,
        root_id: params.root_id,
    })
}

/// Reads the registered roots from the chain and serves them, watched, with a catalogue scanned
/// from them. The decision is already committed, so a failure is reported: a read that fails
/// leaves the previous roots served until the next decision about them or the next start, and a
/// scan that fails the previous catalogue until the next reconciliation (`crate::watching`).
pub(crate) async fn serve_roots(shared: &Arc<Shared>) {
    match shared
        .with_store(|store| catalogue::registered_roots(store))
        .await
    {
        Ok(Ok(roots)) => {
            *shared.roots.write().unwrap_or_else(PoisonError::into_inner) = roots;
            crate::watching::rearm_and_refresh(shared).await;
        }
        Ok(Err(error)) => read_failed(shared, &error.to_string()),
        Err(error) => read_failed(shared, &error),
    }
}

/// A read of the registered roots that failed, printed and logged.
fn read_failed(shared: &Shared, error: &str) {
    eprintln!("overcoil-runtime: reading the roots failed: {error}");
    shared
        .log
        .failed(crate::runtime_log::Failure::CatalogueScan(
            crate::runtime_log::CatalogueScan::Roots,
        ));
}

/// The root as `root.list` lists it to the app, which writes into no root.
fn entry_of(shared: &Shared, root_id: &str, recorded_at: &str) -> RootEntry {
    let roots = shared.roots();
    let catalogue = shared.catalogue();
    let registered = roots.iter().find(|root| root.root.root_id == root_id);
    RootEntry {
        root_id: root_id.to_owned(),
        name: registered
            .map(|root| root.root.name.clone())
            .unwrap_or_default(),
        path: registered
            .map(|root| root.root.path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        state: match registered
            .and_then(|root| catalogue.root(&root.root.name))
            .map(|status| status.availability)
        {
            Some(Availability::Available) => RootState::Available,
            _ => RootState::Unavailable,
        },
        registered_at: registered
            .map(|root| root.registered_at.clone())
            .unwrap_or_else(|| recorded_at.to_owned()),
        writable: false,
    }
}

/// `decision.request_notifications`: starts the one request for the helper's notifications
/// when nobody has answered it, without waiting for the person, and answers where the settings
/// stand now. Nothing is appended.
pub async fn request_notifications(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: DecisionRequestNotificationsParams = parse_params(params)?;
    let notifier = Arc::clone(&shared.notifier);
    let read = tokio::task::spawn_blocking(move || notifier.request())
        .await
        .map_err(|e| internal(e.to_string()))?;
    // What the request read is the latest read, which a status that reads nothing reports.
    if let Some(state) = read {
        shared.keep_notification_state(state);
    }
    let state = read.unwrap_or_else(|| shared.notification_state());
    to_map(&DecisionRequestNotificationsResult {
        notifications: match state {
            NotificationState::Authorized => Notifications::Authorized,
            NotificationState::NotAsked => Notifications::NotAsked,
            NotificationState::Asking => Notifications::Asking,
            NotificationState::Refused => Notifications::Refused,
            NotificationState::Off => Notifications::Off,
            NotificationState::Unavailable => Notifications::Unavailable,
        },
    })
}
