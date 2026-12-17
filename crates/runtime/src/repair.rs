//! The repair package: `spec/results/repair-package.schema.json`.
//!
//! This is the object `repair.build` and `repair.get` carry in `package`, and the two operations
//! that build and read it. Every member is engine-gathered from the run's own records;
//! `spec/results/corrections.md` states what is left out and what is masked.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::result::ResultFile;
use overcoil_protocol::decisions::{
    DecisionShareRepairPackageParams, DecisionShareRepairPackageResult,
    DecisionWriteRepairFileParams, DecisionWriteRepairFileResult,
};
use overcoil_protocol::envelope::{ProtocolError, Request};
use overcoil_protocol::ops::{
    BoundInputs, Capability, ProcessOutcome, RepairBuildParams, RepairGetParams, RepairGetResult,
    RepairPackageCore, RunState, TaskOutcome,
};
use overcoil_protocol::{CommandId, RunId};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::PreparedInvocation;
use overcoil_store::repairs::{NewRepairPackage, RepairOutcome, RepairPackageRow, ShareOutcome};
use overcoil_store::runs::{OutputRow, Request as StoreRequest};

use crate::chain::ChainView;
use crate::decisions::{invalid, store_error};
use crate::digests;
use crate::error;
use crate::ops::{
    Answer, Caller, internal, new_id, parse_params, process_outcome, run_state, task_outcome,
    to_map, visible_run,
};
use crate::platform;
use crate::results;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;
use crate::support::Paths;

/// The one repair package version this crate writes, carried in `overcoil_repair_package`.
pub const REPAIR_PACKAGE_VERSION: u32 = 1;

/// 64 lowercase hexadecimal digits.
pub type Digest = String;

/// What an agent is given so it can propose a revision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairPackage {
    pub overcoil_repair_package: u32,
    pub command: RepairCommand,
    /// Null when the package is for a command that never ran.
    pub run: Option<RepairRun>,
    pub environment: RepairEnvironment,
    /// What the person wrote about what went wrong.
    pub note: Option<String>,
}

/// The command as it stands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairCommand {
    pub command_id: CommandId,
    pub name: String,
    /// The revision a proposed revision is written against.
    pub full_file_revision: Digest,
    pub executable_digest: Digest,
    pub source: String,
}

/// What the run did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairRun {
    pub run_id: RunId,
    pub state: RunState,
    pub inputs: BoundInputs,
    pub process_outcome: Option<ProcessOutcome>,
    pub task_outcome: Option<TaskOutcome>,
    pub result: Option<ResultFile>,
    pub result_diagnostics: Vec<ResultsDiagnostic>,
    pub output: RepairOutput,
}

/// Captured stdout and stderr, redacted and cut to the bound `corrections.md` gives.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairOutput {
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}

/// A profile the run used, with its revision as the `environment` area writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairProfile {
    pub name: String,
    pub revision: String,
}

/// Facts about the run's surroundings, as names and versions. No value of any variable appears.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairEnvironment {
    pub overcoil_version: String,
    pub macos_version: String,
    pub bash_version: Option<String>,
    pub cwd: Option<String>,
    /// The absolute path the top-level executable resolved to, or null when it didn't resolve.
    pub executable: Option<String>,
    pub profiles: Vec<RepairProfile>,
    /// The names of the variables the run received, in ascending byte order.
    pub env_names: Vec<String>,
    /// The names of the slots granted to the run. A slot name grants nothing and is never a value.
    pub secret_slots: Vec<String>,
}

/// The most bytes of each stream a package carries (`spec/results/corrections.md`).
pub const OUTPUT_BOUND: usize = overcoil_protocol::ops::REPAIR_OUTPUT_BOUND;
/// The longest note a package carries, in bytes (`spec/results/repair-package.schema.json`).
pub const NOTE_BOUND: usize = 16_384;
/// The longest source a package carries, in bytes.
pub const SOURCE_BOUND: usize = 1_048_576;

/// A stream cut to [`OUTPUT_BOUND`] bytes by keeping its first and last halves, each ended on a
/// character boundary, and whether anything was cut.
pub fn cut_stream(text: &str) -> (String, bool) {
    if text.len() <= OUTPUT_BOUND {
        return (text.to_owned(), false);
    }
    let half = OUTPUT_BOUND / 2;
    let mut head = half;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - half;
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    (format!("{}{}", &text[..head], &text[tail..]), true)
}

/// The package's output from the run's stored chunks, which the capture already redacted: each
/// stream's data in sequence order, cut to the bound. A gap, a capture that was cut, or a cut
/// here marks it truncated.
pub fn output_of(chunks: &[OutputRow], captured_truncated: bool) -> RepairOutput {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut truncated = captured_truncated;
    for chunk in chunks {
        match &chunk.data {
            Some(data) if chunk.stream == "stderr" => stderr.extend_from_slice(data),
            Some(data) => stdout.extend_from_slice(data),
            None => truncated = true,
        }
    }
    let (stdout, cut_out) = cut_stream(&String::from_utf8_lossy(&stdout));
    let (stderr, cut_err) = cut_stream(&String::from_utf8_lossy(&stderr));
    RepairOutput {
        stdout,
        stderr,
        truncated: truncated || cut_out || cut_err,
    }
}

/// The environment facts a run's prepared invocation records, as names and versions only: the
/// store holds no value to leak. A run that never passed the dispatch boundary has none of the
/// invocation's facts.
pub fn environment_of(
    invocation: Option<&PreparedInvocation>,
    bash_version: Option<String>,
    overcoil_version: &str,
    macos_version: &str,
) -> RepairEnvironment {
    let mut env_names: Vec<String> = invocation
        .and_then(|invocation| invocation.env.as_ref())
        .map(|env| env.iter().map(|e| e.name.clone()).collect())
        .unwrap_or_default();
    env_names.sort();
    env_names.dedup();
    let mut secret_slots: Vec<String> = invocation
        .and_then(|invocation| invocation.env.as_ref())
        .map(|env| env.iter().filter_map(|e| e.slot.clone()).collect())
        .unwrap_or_default();
    secret_slots.sort();
    secret_slots.dedup();
    RepairEnvironment {
        overcoil_version: overcoil_version.to_owned(),
        macos_version: macos_version.to_owned(),
        bash_version,
        cwd: invocation.and_then(|invocation| invocation.cwd.clone()),
        executable: invocation.and_then(|invocation| invocation.executable.clone()),
        profiles: invocation
            .and_then(|invocation| invocation.profiles.as_ref())
            .map(|profiles| {
                profiles
                    .iter()
                    .map(|profile| RepairProfile {
                        name: profile.name.clone(),
                        revision: profile.revision.to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        env_names,
        secret_slots,
    }
}

fn too_large(field: &str, limit: usize, what: &str) -> Box<ProtocolError> {
    error::error(
        "too_large",
        format!("The {what} is longer than a repair package carries."),
        Some(field),
        json!({"limit": limit, "unit": "bytes"}),
    )
}

fn invalid_envelope(op: &str) -> Box<ProtocolError> {
    error::error(
        "invalid_envelope",
        format!("{op} carries a request_id."),
        Some("/request_id"),
        json!({}),
    )
}

fn core_of(row: &RepairPackageRow) -> Result<RepairPackageCore, Box<ProtocolError>> {
    let Some(package_json) = &row.package_json else {
        return Err(error::error(
            "payload_expired",
            "Retention removed this repair package.",
            Some("/params/repair_package_id"),
            json!({"payload": "repair_package"}),
        ));
    };
    Ok(RepairPackageCore {
        repair_package_id: row.repair_package_id.clone(),
        run_id: row.run_id.clone().unwrap_or_default(),
        command_id: row.command_id.clone(),
        full_file_revision: row.full_file_revision.clone(),
        created_at: to_time(row.created_at),
        package: serde_json::from_str(package_json)
            .map_err(|e| internal(format!("the stored repair package: {e}")))?,
    })
}

/// `repair.build`: a package for a run the principal may observe, recorded with its request.
pub async fn build(shared: &Arc<Shared>, caller: &Caller, request: &Request) -> Answer {
    let Some(request_id) = request.request_id.clone() else {
        return Answer {
            result: Err(invalid_envelope(&request.op)),
            request_id: None,
            deduplicated: None,
        };
    };
    let mut deduplicated = Some(false);
    let result = build_inner(shared, caller, request, &request_id, &mut deduplicated).await;
    Answer {
        result,
        request_id: Some(request_id),
        deduplicated,
    }
}

async fn build_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &Request,
    request_id: &str,
    deduplicated: &mut Option<bool>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RepairBuildParams = parse_params(&request.params)?;
    let principal_id = caller.principal.principal_id.clone();
    let params_digest =
        digests::sha256_hex(Value::Object(request.params.clone()).to_string().as_bytes());
    let lookup = (principal_id.clone(), request_id.to_owned());
    let earlier = shared
        .with_store(move |store| store.earlier_submission(&lookup.0, &lookup.1))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    if let Some(earlier) = earlier
        && (earlier.op != request.op || earlier.params_digest != params_digest)
    {
        return Err(request_id_conflict(&earlier.op));
    }
    if let Some(note) = &params.note {
        if note.is_empty() {
            return Err(error::error(
                "invalid_params",
                "The note is empty; send null for no note.",
                Some("/params/note"),
                json!({}),
            ));
        }
        if note.len() > NOTE_BOUND {
            return Err(too_large("/params/note", NOTE_BOUND, "note"));
        }
    }
    let run = visible_run(shared, caller, params.run_id.clone()).await?;
    let (run_id, command_id, revision) = (
        run.run_id.clone(),
        run.command_id.clone(),
        run.full_file_revision.clone(),
    );
    let (invocation, chunks, source, stored_result) = shared
        .with_store(move |store| {
            let invocation = store.prepared_invocation(&run_id)?;
            let (chunks, _) = store.output(&run_id, 0, usize::MAX, None, u64::MAX)?;
            let source = store.revision_source(&command_id, &revision)?;
            let stored_result = store.run_result(&run_id)?;
            Ok::<_, overcoil_store::chain::StoreError>((invocation, chunks, source, stored_result))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let source = match source {
        Some(Some(bytes)) => String::from_utf8(bytes)
            .map_err(|_| internal("a recorded revision is not UTF-8".to_owned()))?,
        Some(None) => {
            return Err(error::error(
                "payload_expired",
                "Retention removed the bytes of the revision the run used.",
                Some("/params/run_id"),
                json!({"payload": "source"}),
            ));
        }
        None => {
            return Err(internal(format!(
                "no recorded revision {} of {}",
                run.full_file_revision, run.command_id
            )));
        }
    };
    if source.len() > SOURCE_BOUND {
        return Err(too_large(
            "/params/run_id",
            SOURCE_BOUND,
            "command\u{2019}s source",
        ));
    }
    // The run's stored result: the normalized, redacted result of a valid file and every
    // diagnostic reading it produced. A run whose file was never read, or whose result retention
    // removed, quotes none.
    let (result, result_diagnostics) = stored_result
        .as_ref()
        .map(results::stored)
        .unwrap_or_default();
    let captured_truncated = run.stdout.as_ref().is_some_and(|c| c.truncated)
        || run.stderr.as_ref().is_some_and(|c| c.truncated);
    let package = RepairPackage {
        overcoil_repair_package: REPAIR_PACKAGE_VERSION,
        command: RepairCommand {
            command_id: run.command_id.clone(),
            name: run.name.clone(),
            full_file_revision: run.full_file_revision.clone(),
            executable_digest: run.executable_digest.clone(),
            source,
        },
        run: Some(RepairRun {
            run_id: run.run_id.clone(),
            state: run_state(&run.state),
            inputs: serde_json::from_str(&run.inputs_json).unwrap_or_default(),
            process_outcome: process_outcome(&run),
            task_outcome: task_outcome(&run),
            result,
            result_diagnostics,
            output: output_of(&chunks, captured_truncated),
        }),
        environment: environment_of(
            invocation.as_ref(),
            run.bash_version.clone(),
            &shared.product_version,
            &platform::macos_version(),
        ),
        note: params.note.clone(),
    };
    let now = shared.now_ms();
    let repair_package_id = new_id(shared, "rpk_")?;
    let package_json = serde_json::to_string(&package)
        .map_err(|e| internal(format!("the repair package: {e}")))?;
    let new = NewRepairPackage {
        repair_package_id,
        run_id: run.run_id.clone(),
        command_id: run.command_id.clone(),
        full_file_revision: run.full_file_revision.clone(),
        created_at: now,
        package_json,
    };
    let store_request = StoreRequest {
        principal_id,
        request_id: request_id.to_owned(),
        op: request.op.clone(),
        params_digest,
        submitted_at: now,
    };
    let recorded = new.clone();
    let outcome = shared
        .with_store(move |store| store.record_repair_package(&store_request, &recorded))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let core = match outcome {
        RepairOutcome::Created => RepairPackageCore {
            repair_package_id: new.repair_package_id,
            run_id: new.run_id,
            command_id: new.command_id,
            full_file_revision: new.full_file_revision,
            created_at: to_time(now),
            package: match serde_json::to_value(&package) {
                Ok(Value::Object(map)) => map,
                _ => return Err(internal("the repair package is not an object".to_owned())),
            },
        },
        RepairOutcome::Replayed(row) => {
            *deduplicated = Some(true);
            core_of(&row)?
        }
        RepairOutcome::Conflict { op } => return Err(request_id_conflict(&op)),
    };
    to_map(&core)
}

fn request_id_conflict(op: &str) -> Box<ProtocolError> {
    error::error(
        "request_id_conflict",
        "This request ID was used with different parameters.",
        Some("/request_id"),
        json!({"op": op}),
    )
}

/// `repair.get`: with `repair.read_all` any package, with who built it and who it is shared
/// with; with `repair.read_own` a package of a run the principal reads with `runs.observe_own` or
/// `runs.observe_all`, followed to its origin; with `repair.read_shared` a package the person
/// shared with the principal; and neither of those members but with `repair.read_all`. Any other package is `not_found`, so a principal learns nothing
/// of packages it may not read.
pub async fn get(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: RepairGetParams = parse_params(params)?;
    let id = params.repair_package_id.clone();
    let reader = caller.clone();
    let (row, of_a_read_run) = shared
        .with_store(move |store| {
            let row = store.repair_package(&id)?;
            let run_id = row.as_ref().and_then(|row| row.run_id.clone());
            let of_a_read_run = match run_id {
                Some(run_id) if reader.has(Capability::RepairReadOwn) => {
                    match store.run(&run_id)? {
                        Some(run) => {
                            let origin = crate::ops::origin_of(store, &run)?;
                            // Output and files are never read through the scheduled-runs grant,
                            // so neither is a package.
                            matches!(
                                reader.reach(&origin),
                                Some(
                                    crate::observation::Reach::Own | crate::observation::Reach::All
                                )
                            )
                        }
                        None => false,
                    }
                }
                _ => false,
            };
            Ok::<_, overcoil_store::chain::StoreError>((row, of_a_read_run))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let all = caller.has(Capability::RepairReadAll);
    let row = row.filter(|row| {
        all || of_a_read_run
            || (caller.has(Capability::RepairReadShared)
                && row.shared_with.contains(&caller.principal.principal_id))
    });
    let Some(row) = row else {
        return Err(error::error(
            "not_found",
            "No repair package this client may read has that ID.",
            Some("/params/repair_package_id"),
            json!({"resource": "repair_package"}),
        ));
    };
    let result = RepairGetResult {
        core: core_of(&row)?,
        created_by: all.then(|| row.principal_id.clone()),
        shared_with: all.then(|| row.shared_with.clone()),
    };
    to_map(&result)
}

/// `decision.share_repair_package` (`spec/policy/decisions.md`, repair packages): the person
/// lets one enrolled client with `repair.read_shared` read a package. The chain is read and the
/// package row written in one hold on the store, and no record is appended.
pub async fn share(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionShareRepairPackageParams = parse_params(params)?;
    let now = shared.now_ms();
    let (package_id, principal_id) = (params.repair_package_id, params.principal_id);
    let result = shared
        .with_store(move |store| {
            let not_found = |resource: &str, field: &str| {
                error::error(
                    "not_found",
                    format!("No {} has that ID.", resource.replace('_', " ")),
                    Some(field),
                    json!({"resource": resource}),
                )
            };
            if store.repair_package(&package_id).map_err(store_error)?.is_none() {
                return Err(not_found("repair_package", "/params/repair_package_id"));
            }
            let records = store.records().map_err(store_error)?;
            let enrollment = (principal_id != APP_PRINCIPAL_ID)
                .then(|| ChainView::new(&records).enrollment(&principal_id))
                .flatten()
                .ok_or_else(|| not_found("client", "/params/principal_id"))?;
            if !enrollment
                .payload
                .capabilities
                .contains(&Capability::RepairReadShared)
            {
                return Err(invalid(
                    "/params/principal_id",
                    "This client can\u{2019}t read shared repair packages: its capabilities don\u{2019}t include repair.read_shared.",
                ));
            }
            match store
                .share_repair_package(&package_id, &principal_id)
                .map_err(store_error)?
            {
                ShareOutcome::Shared(shared_with) => Ok(DecisionShareRepairPackageResult {
                    repair_package_id: package_id,
                    shared_with,
                    recorded_at: to_time(now),
                }),
                ShareOutcome::NotFound => {
                    Err(not_found("repair_package", "/params/repair_package_id"))
                }
                ShareOutcome::Expired => Err(error::error(
                    "payload_expired",
                    "Retention removed this repair package.",
                    Some("/params/repair_package_id"),
                    json!({"payload": "repair_package"}),
                )),
            }
        })
        .await
        .map_err(internal)??;
    to_map(&result)
}

/// `decision.write_repair_file` (`spec/policy/decisions.md`): the person hands a failed run's
/// repair package to their own agent with Fix with. The runtime writes the package's stored
/// document, exactly as `repair.build` built and redacted it, to `<support>/fixes/<run id>.json`,
/// owner-only, and answers the file's path. No record is appended and the store doesn't change.
pub async fn write_file(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionWriteRepairFileParams = parse_params(params)?;
    let now = shared.now_ms();
    let id = params.repair_package_id.clone();
    let row = shared
        .with_store(move |store| store.repair_package(&id))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let Some(row) = row else {
        return Err(error::error(
            "not_found",
            "No repair package has that ID.",
            Some("/params/repair_package_id"),
            json!({"resource": "repair_package"}),
        ));
    };
    let Some(document) = row.package_json else {
        return Err(error::error(
            "payload_expired",
            "Retention removed this repair package.",
            Some("/params/repair_package_id"),
            json!({"payload": "repair_package"}),
        ));
    };
    let Some(run_id) = row.run_id.filter(|run_id| is_run_id(run_id)) else {
        return Err(invalid(
            "/params/repair_package_id",
            "This repair package is for a command that never ran, so there is no run to write its file for.",
        ));
    };
    let paths = shared.paths.clone();
    let file_run = run_id.clone();
    let path =
        tokio::task::spawn_blocking(move || write_fix_file(&paths, &file_run, document.as_bytes()))
            .await
            .map_err(|e| internal(format!("writing the repair file: {e}")))?
            .map_err(|e| internal(format!("writing the repair file: {e}")))?;
    let result = DecisionWriteRepairFileResult {
        repair_package_id: params.repair_package_id,
        run_id,
        path: path.to_string_lossy().into_owned(),
        written_at: to_time(now),
    };
    to_map(&result)
}

/// Whether `text` has a run ID's form, so it names one file inside the fixes folder.
fn is_run_id(text: &str) -> bool {
    text.strip_prefix("run_").is_some_and(|rest| {
        !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// Writes `bytes` to the run's fix file, owner-only: `<support>/fixes`, of mode `0700`, created
/// when absent and refused when it is a link or not a directory; the document written to the
/// partial file beside the target, never following a link, then renamed over the target, which
/// is refused when it is a link or not a regular file. A failed write removes the partial file.
pub fn write_fix_file(paths: &Paths, run_id: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    private_folder(&paths.fixes)?;
    let target = paths.fix_file_of(run_id);
    match fs::symlink_metadata(&target) {
        Ok(meta) if !meta.file_type().is_file() => {
            return Err(io::Error::other(format!(
                "{} is a link or not a regular file",
                target.display()
            )));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let partial = paths.fix_partial_of(run_id);
    let written = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&partial)?;
        // A partial file an earlier write left keeps its mode through `open`; this one is set.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&partial, &target)
    })();
    if let Err(error) = written {
        if fs::symlink_metadata(&partial).is_ok_and(|meta| meta.file_type().is_file()) {
            let _ = fs::remove_file(&partial);
        }
        return Err(error);
    }
    Ok(target)
}

/// The fixes folder: a real directory of mode `0700`, created when absent; a link or anything
/// else there is refused rather than followed.
fn private_folder(folder: &Path) -> io::Result<()> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.file_type().is_dir() => {
            if meta.permissions().mode() & 0o777 != 0o700 {
                fs::set_permissions(folder, fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Ok(_) => Err(io::Error::other(format!(
            "{} is a link or not a directory",
            folder.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(folder)
        }
        Err(error) => Err(error),
    }
}

/// Removes a run's fix file and any partial one beside it, as retention does when the run loses
/// its payloads or a repair package of the run expires. A link there is removed, never followed;
/// a fixes folder that is a link is left alone.
pub fn remove_fix_files(paths: &Paths, run_id: &str) {
    if !is_run_id(run_id)
        || !fs::symlink_metadata(&paths.fixes).is_ok_and(|meta| meta.file_type().is_dir())
    {
        return;
    }
    for path in [paths.fix_file_of(run_id), paths.fix_partial_of(run_id)] {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => eprintln!(
                "overcoil-runtime: removing {} failed: {error}",
                path.display()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(seq: u64, stream: &str, data: Option<&[u8]>) -> OutputRow {
        OutputRow {
            seq,
            stream: stream.to_owned(),
            kind: if data.is_some() { "data" } else { "gap" }.to_owned(),
            offset: 0,
            length: data.map_or(4, <[u8]>::len) as u64,
            data: data.map(<[u8]>::to_vec),
            redacted: data.map(|_| false),
        }
    }

    #[test]
    fn a_long_stream_keeps_its_first_and_last_halves_on_character_boundaries() {
        let short = "x".repeat(OUTPUT_BOUND);
        assert_eq!(cut_stream(&short), (short.clone(), false));
        let long = format!("{}{}", "a".repeat(OUTPUT_BOUND), "b".repeat(OUTPUT_BOUND));
        let (cut, truncated) = cut_stream(&long);
        assert!(truncated);
        assert_eq!(cut.len(), OUTPUT_BOUND);
        assert!(cut.starts_with('a') && cut.ends_with('b'));
        // A three-byte character at the cut is never split.
        let wide = "\u{20ac}".repeat(OUTPUT_BOUND);
        let (cut, truncated) = cut_stream(&wide);
        assert!(truncated);
        assert!(cut.len() <= OUTPUT_BOUND);
        assert!(cut.chars().all(|c| c == '\u{20ac}'));
    }

    #[test]
    fn output_joins_each_stream_and_a_gap_or_a_cut_capture_marks_it_truncated() {
        let chunks = [
            chunk(1, "stdout", Some(b"one ")),
            chunk(2, "stderr", Some(b"err")),
            chunk(3, "stdout", Some(b"two")),
        ];
        let output = output_of(&chunks, false);
        assert_eq!(
            (
                output.stdout.as_str(),
                output.stderr.as_str(),
                output.truncated
            ),
            ("one two", "err", false)
        );
        assert!(output_of(&chunks, true).truncated);
        let gapped = [chunk(1, "stdout", Some(b"a")), chunk(2, "stdout", None)];
        let output = output_of(&gapped, false);
        assert_eq!((output.stdout.as_str(), output.truncated), ("a", true));
    }
}
