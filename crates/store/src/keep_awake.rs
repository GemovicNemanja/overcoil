//! What "Keep this Mac awake while a step runs" reads of the store (`spec/policy/decisions.md`,
//! keeping the Mac awake): which commands have an active process. The setting itself is the
//! settings file's, resolved for each run's command and schedule; the `settings` row's
//! `keep_awake` that an earlier release wrote is read by nothing.

use crate::chain::StoreError;
use crate::open::Store;

/// The identities used to resolve `runs.keep_mac_awake` for a process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldRun {
    pub command_id: String,
    pub schedule_id: Option<String>,
}

impl Store {
    /// Every run that can have a process: a run in `starting` or `running` that isn't
    /// a flow's own run, a step's and a service's included, and a poll's step run only while one
    /// of its attempts is `starting` or `running`. A flow's own run starts no process, so a flow
    /// waiting on a person, an offer or a poll's next attempt counts for nothing.
    pub fn held_runs(&self) -> Result<Vec<HeldRun>, StoreError> {
        let mut statement = self.conn.prepare_cached(&format!(
            "{} SELECT a.command_id, o.schedule_id FROM active a
                  LEFT JOIN origins o ON o.subject = a.run_id ORDER BY a.position",
            crate::runs::PROCESSES
        ))?;
        let rows = statement
            .query_map([""], |row| {
                Ok(HeldRun {
                    command_id: row.get(0)?,
                    schedule_id: row.get(1)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
