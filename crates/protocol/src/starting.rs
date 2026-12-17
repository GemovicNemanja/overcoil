//! How a client waits out a runtime that is still starting (`spec/protocol/transport.md`,
//! connecting). While restart recovery runs, the runtime answers every operation but
//! `runtime.status` with `runtime_starting`, so a client sends the request again after
//! [`StartingRetry::interval`], for at most [`StartingRetry::bound`] from the first refusal, and
//! then reports `runtime_starting`. The clock is the client's: this type only decides.

use std::time::Duration;

/// The error code a client retries.
pub const RUNTIME_STARTING: &str = "runtime_starting";

/// The wait between attempts and how long a client keeps trying.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartingRetry {
    /// How long a client waits after a refusal before it sends the request again.
    pub interval: Duration,
    /// How long after the first refusal a client may still send the request again.
    pub bound: Duration,
}

impl StartingRetry {
    /// The values `spec/protocol/transport.md` gives: 250 ms and 8 s. Recovery's longest part
    /// is stopping the processes a run left, at most about 4 s (a 2 s grace after `SIGTERM`,
    /// then at most 2 s more after `SIGKILL`), so the bound covers that twice over, leaving as
    /// much again for the recovery transaction, the catalogue scan and reconciliation on a
    /// busy Mac just after login. The interval adds at most a quarter of a second once recovery
    /// ends and sends at most 32 requests the runtime answers without touching the store.
    pub const SPECIFIED: Self = Self {
        interval: Duration::from_millis(250),
        bound: Duration::from_secs(8),
    };

    /// Whether a client that has waited `waited` since the first refusal may wait
    /// [`interval`](Self::interval) and send the request again.
    pub fn allows(&self, waited: Duration) -> bool {
        waited.saturating_add(self.interval) <= self.bound
    }
}

impl Default for StartingRetry {
    fn default() -> Self {
        Self::SPECIFIED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_retry_is_allowed_while_its_wait_ends_within_the_bound() {
        let retry = StartingRetry::SPECIFIED;
        assert!(retry.allows(Duration::ZERO));
        assert!(retry.allows(Duration::from_millis(7_750)));
        assert!(!retry.allows(Duration::from_millis(7_751)));
        assert!(!retry.allows(Duration::MAX));
        assert_eq!(StartingRetry::default(), retry);
        // At most 32 attempts after the first refusal.
        let attempts = (0..)
            .take_while(|n| retry.allows(retry.interval * *n))
            .count();
        assert_eq!(attempts, 32);
    }
}
