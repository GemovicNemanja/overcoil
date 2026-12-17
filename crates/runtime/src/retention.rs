//! The retention job (`spec/storage/retention.md`, The job): batches of the store's retention
//! transaction, each followed by the deletion of the artifact files it marked, until nothing more
//! is due. The runtime runs it at startup after recovery and reconciliation, after every finish
//! transaction, and once every [`INTERVAL_MS`] after the last run.

use overcoil_store::artifacts::RetentionPoint;
use overcoil_store::chain::StoreError;
use overcoil_store::open::Store;
use overcoil_store::retention::Swept;

use crate::artifacts;
use crate::support::Paths;

/// How often the job runs while the runtime serves: every 24 hours.
pub const INTERVAL_MS: i64 = 86_400_000;

/// Runs the job at `now_ms` and answers every batch it committed. `crash` is asked at both
/// `retention` points of `spec/storage/crash-points.json` for each batch; the runtime passes one
/// that never stops. A file a batch fails to delete is deleted at the next start's
/// reconciliation, because its row already says it was removed.
pub fn sweep(
    store: &mut Store,
    paths: &Paths,
    now_ms: i64,
    crash: &mut dyn FnMut(RetentionPoint) -> bool,
) -> Result<Vec<Swept>, StoreError> {
    let mut batches = Vec::new();
    loop {
        let swept = store.retention_batch(now_ms, crash)?;
        artifacts::delete_marked(store, &paths.runs, &swept.artifacts)?;
        remove_fix_files(store, paths, &swept);
        if crash(RetentionPoint::AfterDelete) {
            return Err(StoreError::RetentionCrashed(RetentionPoint::AfterDelete));
        }
        let more = swept.more;
        batches.push(swept);
        if !more {
            return Ok(batches);
        }
    }
}

/// [`sweep`] as the runtime runs it, keeping problems `problem_keep_days` days, the settings
/// file's `problems.keep_days` as its latest read gives it, and printing and logging a failure
/// instead of returning it: the store stays the authority, and what a failed run left is swept
/// the next time.
pub fn sweep_now(
    store: &mut Store,
    paths: &Paths,
    now_ms: i64,
    problem_keep_days: u64,
    log: &crate::runtime_log::RuntimeLog,
) {
    store.set_problem_keep_days(problem_keep_days);
    if let Err(error) = sweep(store, paths, now_ms, &mut |_| false) {
        eprintln!("overcoil-runtime: the retention job failed: {error}");
        log.failed(crate::runtime_log::Failure::Housekeeping(
            crate::runtime_log::Housekeeping::Retention,
        ));
    }
}

/// Removes Fix with's file of every run whose payloads the batch removed and of every run whose
/// repair package it cleared (`spec/storage/retention.md`, The job). A package whose row can't be
/// read leaves its run's file to a later batch that removes the run's payloads.
fn remove_fix_files(store: &mut Store, paths: &Paths, swept: &Swept) {
    let mut runs: Vec<String> = swept.payloads_removed.clone();
    for package in &swept.packages_expired {
        if let Ok(Some(row)) = store.repair_package(package)
            && let Some(run_id) = row.run_id
        {
            runs.push(run_id);
        }
    }
    runs.sort();
    runs.dedup();
    for run_id in &runs {
        crate::repair::remove_fix_files(paths, run_id);
    }
}
