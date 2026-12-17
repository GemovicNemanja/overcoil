//! What a start does about the work an earlier runtime left, after the store's recover transaction
//! has settled every run (`spec/storage/transactions.md`, recover): it stops the process groups
//! an earlier runtime left running, and brings the run directories in line with the store
//! (`spec/storage/layout.md`). Nothing here replays a run or records an outcome for one: a run
//! the recover transaction ended `interrupted_unknown` stays so whatever is found.
//!
//! It also names the crash points a run passes outside any store transaction, which a test asks
//! the executor to pause at through [`Pause`], so it can kill the runtime there.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use overcoil_engine::process::{self, Groups};
use overcoil_store::open::Store;
use overcoil_store::runs::{LeftProcess, is_terminal};

use crate::platform::{self, ProcessInfo};
use crate::runtime_log::{Failure, RuntimeLog};

/// The points of `spec/storage/crash-points.json` a run passes outside any store transaction, in
/// the registry's words and order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunPoint {
    /// The run directory exists and the secrets resolved; the process is not yet created.
    SpawnBefore,
    /// The process exists; the started transaction has not begun.
    SpawnAfter,
    /// The process exited and was reaped; the result has not been read.
    ExitObserved,
}

impl RunPoint {
    pub const ALL: [Self; 3] = [Self::SpawnBefore, Self::SpawnAfter, Self::ExitObserved];

    /// The registry's name for the point.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SpawnBefore => "spawn.before",
            Self::SpawnAfter => "spawn.after",
            Self::ExitObserved => "exit.observed",
        }
    }
}

/// Called by the executor at each [`RunPoint`] a run passes. The runtime a binary starts has
/// none; a test gives one that stops the executor there so the process can be killed at the
/// point, as it would be by a crash.
pub type Pause = Arc<dyn Fn(RunPoint) + Send + Sync>;

/// Whether a live process is the one a run left: the same process ID with the same start time,
/// still the leader of its own process group, under this user. A process ID alone is never
/// enough, because the system reuses it.
pub fn recognizes(left: &LeftProcess, found: Option<ProcessInfo>, uid: u32) -> bool {
    let Ok(pid) = u32::try_from(left.process_id) else {
        return false;
    };
    found.is_some_and(|info| {
        info.started_at_ms == left.process_started_at && info.group == pid && info.uid == uid
    })
}

/// Stops the process group of every process an earlier runtime left that is still alive and
/// recognized, all at once and each as a run's group is stopped
/// (`spec/environment/baseline.md`, Stopping a run), and returns the runs whose group it
/// stopped, logging how many it found and stopped. A group whose leader has exited is not
/// recognized, so its processes escape supervision, as a process that leaves its group does.
pub async fn stop_left_processes(
    left: Vec<LeftProcess>,
    groups: Arc<dyn Groups>,
    grace: Duration,
    log: &RuntimeLog,
) -> Vec<String> {
    let uid = platform::current_uid();
    let mut stopping = Vec::new();
    for run in left {
        let Ok(pid) = u32::try_from(run.process_id) else {
            continue;
        };
        if !recognizes(&run, platform::process_info(pid), uid) {
            continue;
        }
        eprintln!(
            "overcoil-runtime: stopping process group {pid}, left running by run {} when an earlier runtime stopped",
            run.run_id
        );
        let groups = Arc::clone(&groups);
        stopping.push((
            run.run_id,
            tokio::spawn(process::stop_group(groups, pid, grace)),
        ));
    }
    let found = stopping.len() as u64;
    let mut stopped = Vec::new();
    for (run_id, task) in stopping {
        match task.await {
            Ok(true) => stopped.push(run_id),
            Ok(false) => eprintln!(
                "overcoil-runtime: the process group of run {run_id} still held a process after it was forced to end"
            ),
            Err(error) => eprintln!(
                "overcoil-runtime: stopping the process group of run {run_id} failed: {error}"
            ),
        }
    }
    if found > 0 {
        log.failed(Failure::ProcessesLeftRunning {
            found,
            stopped: stopped.len() as u64,
        });
    }
    stopped
}

/// What reconciling the run directories changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reconciled {
    /// Run directories deleted: the store does not know the run, or keeps no artifact of it.
    pub directories_removed: Vec<String>,
    /// Files and links under a kept run's `artifacts` that no row names as present, deleted.
    pub files_removed: Vec<String>,
    /// Artifact rows whose file was gone, marked removed with reason `missing`.
    pub rows_marked_missing: u64,
}

/// Brings every run directory under `runs` in line with the store (`spec/storage/layout.md`):
/// a directory whose run the store does not know, or whose artifacts are all recorded as
/// removed, is deleted; in a kept one, a file under `artifacts` no row names as present is
/// deleted, a row whose file is gone is marked removed with reason `missing`, and everything
/// beside `artifacts` is removed. A run that is not terminal is left alone. Only real
/// directories are walked: no symbolic link is followed, and an entry that is not a directory is
/// left where it is.
pub fn reconcile_run_directories(
    store: &mut Store,
    runs: &Path,
    now_ms: i64,
) -> io::Result<Reconciled> {
    let mut reconciled = Reconciled::default();
    let entries = match fs::read_dir(runs) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(reconciled),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let dir = entry.path();
        let run = store.run(&name).map_err(io::Error::other)?;
        let Some(run) = run else {
            fs::remove_dir_all(&dir)?;
            reconciled.directories_removed.push(name);
            continue;
        };
        if !is_terminal(&run.state) {
            continue;
        }
        let rows = store.artifact_rows(&name).map_err(io::Error::other)?;
        let present: BTreeSet<&str> = rows
            .iter()
            .filter(|row| !row.removed)
            .map(|row| row.path.as_str())
            .collect();
        let artifacts = dir.join("artifacts");
        // Only a real directory is walked: an `artifacts` a command replaced with a link is
        // removed as a link, and what it points at is never reached.
        match fs::symlink_metadata(&artifacts) {
            Ok(meta) if !meta.file_type().is_dir() => {
                fs::remove_file(&artifacts)?;
                reconciled.files_removed.push(format!("{name}/artifacts"));
            }
            _ => {}
        }
        let mut found = BTreeSet::new();
        walk(&artifacts, "", &mut |relative, path| {
            if present.contains(relative) {
                found.insert(relative.to_owned());
                Ok(())
            } else {
                fs::remove_file(path)?;
                reconciled.files_removed.push(format!("{name}/{relative}"));
                Ok(())
            }
        })?;
        let gone: Vec<String> = present
            .iter()
            .filter(|path| !found.contains(**path))
            .map(|path| (*path).to_owned())
            .collect();
        if !gone.is_empty() {
            reconciled.rows_marked_missing += store
                .mark_artifacts_missing(&name, &gone, now_ms)
                .map_err(io::Error::other)?;
        }
        if found.is_empty() {
            fs::remove_dir_all(&dir)?;
            reconciled.directories_removed.push(name);
            continue;
        }
        for inside in fs::read_dir(&dir)? {
            let inside = inside?;
            if inside.file_name() == "artifacts" {
                continue;
            }
            if inside.file_type()?.is_dir() {
                fs::remove_dir_all(inside.path())?;
            } else {
                fs::remove_file(inside.path())?;
            }
        }
    }
    Ok(reconciled)
}

/// Calls `visit` with the `/`-separated path relative to the walk's start and the full path of
/// every entry under `dir` that is not a directory, without following a symbolic link.
fn walk(
    dir: &Path,
    prefix: &str,
    visit: &mut dyn FnMut(&str, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), &relative, visit)?;
        } else {
            visit(&relative, &entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn left(pid: i64, started: i64) -> LeftProcess {
        LeftProcess {
            run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            process_id: pid,
            process_started_at: started,
        }
    }

    fn info(started: i64, group: u32, uid: u32) -> Option<ProcessInfo> {
        Some(ProcessInfo {
            started_at_ms: started,
            parent: 1,
            group,
            uid,
        })
    }

    #[test]
    fn a_process_is_recognized_by_its_id_start_time_group_and_user() {
        assert!(recognizes(&left(4242, 1_000), info(1_000, 4242, 501), 501));
        assert!(
            !recognizes(&left(4242, 1_000), None, 501),
            "no process has the ID"
        );
        assert!(
            !recognizes(&left(4242, 1_000), info(1_001, 4242, 501), 501),
            "a reused ID started at another instant"
        );
        assert!(
            !recognizes(&left(4242, 1_000), info(1_000, 17, 501), 501),
            "the process no longer leads its group"
        );
        assert!(
            !recognizes(&left(4242, 1_000), info(1_000, 4242, 0), 501),
            "another user's process"
        );
        assert!(!recognizes(&left(-1, 1_000), info(1_000, 4242, 501), 501));
    }

    #[test]
    fn the_points_are_the_registrys_outside_any_transaction() {
        let registry = overcoil_fixtures::spec_json("storage/crash-points.json").unwrap();
        let listed: Vec<String> = registry["points"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|point| point["transaction"].is_null())
            .map(|point| point["point"].as_str().unwrap().to_owned())
            .collect();
        let known: Vec<&str> = RunPoint::ALL.iter().map(|point| point.as_str()).collect();
        assert_eq!(listed, known, "the points are the registry's, in its order");
    }
}
