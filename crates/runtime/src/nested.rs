//! Nested-run rejection (`spec/protocol/principals.md`, Nested runs): a session opened from
//! inside a run is refused at `session.hello`, on either endpoint, when the caller sends a run
//! context or when the connecting process descends from a process the runtime started for a run
//! that has not ended.
//!
//! The decision is a pure walk over what the kernel reports of each process, so every case of
//! `spec/protocol/fixtures/nested-runs.json` can be driven with a process table a test supplies;
//! the session gives it the platform's.

use std::collections::HashSet;

/// A process as the kernel identifies it: its ID together with its start time, so a reused ID
/// never matches the process that had it before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// The kernel's start time of the process, in Unix milliseconds.
    pub started_at_ms: i64,
}

/// What the kernel reports of one live process for the walk: when it started and its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ancestor {
    pub started_at_ms: i64,
    pub parent: u32,
}

/// Which signal refused the session: the error's `signal` detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    RunContext,
    Ancestry,
}

impl Signal {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunContext => "run_context",
            Self::Ancestry => "ancestry",
        }
    }
}

/// The signal that refuses a session, or none. `run_context` wins when both hold. `peer` is the
/// connecting process as the kernel named it, `runs` the processes started for runs that have
/// not ended, and `lookup` the kernel's record of a live process.
pub fn signal(
    run_context: Option<&str>,
    peer: Option<u32>,
    runs: &[ProcessIdentity],
    lookup: impl Fn(u32) -> Option<Ancestor>,
) -> Option<Signal> {
    if run_context.is_some_and(|context| !context.is_empty()) {
        return Some(Signal::RunContext);
    }
    let peer = peer?;
    descends_from_run(peer, runs, lookup).then_some(Signal::Ancestry)
}

/// Whether `pid`, or any of its ancestors, is one of `runs`. The walk ends at the first process
/// the kernel has no record of, at the system's first process, and at a process it has already
/// visited.
pub fn descends_from_run(
    pid: u32,
    runs: &[ProcessIdentity],
    lookup: impl Fn(u32) -> Option<Ancestor>,
) -> bool {
    if runs.is_empty() {
        return false;
    }
    let mut visited = HashSet::new();
    let mut current = pid;
    while current > 1 && visited.insert(current) {
        let Some(process) = lookup(current) else {
            return false;
        };
        let identity = ProcessIdentity {
            pid: current,
            started_at_ms: process.started_at_ms,
        };
        if runs.contains(&identity) {
            return true;
        }
        current = process.parent;
    }
    false
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn table(entries: &[(u32, i64, u32)]) -> HashMap<u32, Ancestor> {
        entries
            .iter()
            .map(|&(pid, started_at_ms, parent)| {
                (
                    pid,
                    Ancestor {
                        started_at_ms,
                        parent,
                    },
                )
            })
            .collect()
    }

    #[test]
    fn a_parent_cycle_ends_the_walk() {
        let processes = table(&[(10, 1, 11), (11, 1, 10)]);
        let runs = [ProcessIdentity {
            pid: 12,
            started_at_ms: 1,
        }];
        assert!(!descends_from_run(10, &runs, |pid| processes
            .get(&pid)
            .copied()));
    }

    #[test]
    fn the_peer_itself_can_be_a_runs_process() {
        let processes = table(&[(10, 5, 1)]);
        let runs = [ProcessIdentity {
            pid: 10,
            started_at_ms: 5,
        }];
        assert!(descends_from_run(10, &runs, |pid| processes
            .get(&pid)
            .copied()));
    }

    #[test]
    fn an_unknown_peer_passes_only_the_run_context_check() {
        let runs = [ProcessIdentity {
            pid: 10,
            started_at_ms: 5,
        }];
        assert_eq!(signal(None, None, &runs, |_| None), None);
        assert_eq!(
            signal(Some("run_x"), None, &runs, |_| None),
            Some(Signal::RunContext)
        );
    }
}
