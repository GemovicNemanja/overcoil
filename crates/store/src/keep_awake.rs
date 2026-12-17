//! What "Keep this Mac awake while a step runs" reads of the store (`spec/policy/decisions.md`,
//! keeping the Mac awake): whether a process of a run is running. The setting itself is the
//! settings file's; the `settings` row's `keep_awake` that an earlier release wrote is read by
//! nothing.

use crate::chain::StoreError;
use crate::open::Store;

impl Store {
    /// Whether a process of a run may be running: a run in `starting` or `running` that isn't a
    /// flow's own run, a step's and a service's included, and for a poll's step run only while
    /// one of its attempts is `starting` or `running`. A flow's own run starts no process, so a
    /// flow waiting on a person, an offer or a poll's next attempt counts for nothing.
    pub fn holds_runs_past_boundary(&self) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (
               SELECT 1 FROM runs
               WHERE state IN ('starting', 'running') AND flow = 0
                 AND (NOT EXISTS (SELECT 1 FROM poll_attempts WHERE poll_attempts.run_id = runs.run_id)
                      OR EXISTS (SELECT 1 FROM poll_attempts
                                 WHERE poll_attempts.run_id = runs.run_id
                                   AND poll_attempts.state IN ('starting', 'running'))))",
            [],
            |row| row.get(0),
        )?)
    }
}
