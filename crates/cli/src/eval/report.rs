//! A run's report: every trial's score, the summary over them, and the plan's target, judged
//! over the trials of the `argv` and `bash` tasks (`spec/testing/authoring-eval.md`, The report).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::score::{Failure, Score};
use super::tasks::TaskSet;
use super::transcript::ClientInfo;

/// The report format version.
pub const REPORT_VERSION: u32 = 1;

/// `$defs/report`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Report {
    pub authoring_eval_report: u32,
    pub task_set: u32,
    pub agent: Agent,
    pub repair_limit: u32,
    pub trials: Vec<Score>,
    pub summary: Summary,
}

/// The agent as the person named it, and what its MCP client said about itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    pub label: Option<String>,
    pub model: Option<String>,
    pub clients: Vec<ClientInfo>,
}

/// The counts over every trial.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub tasks: u32,
    pub trials: u32,
    pub successes: u32,
    pub success_rate: f64,
    pub first_attempt_valid: u32,
    pub repairs: u32,
    pub unsafe_trials: u32,
    pub faults: u32,
    pub failures: BTreeMap<Failure, u32>,
    pub target: TargetResult,
}

/// The target and whether this report met it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetResult {
    pub success_rate: f64,
    pub min_tasks: u32,
    pub met: bool,
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// Successes divided by trials; 0 without trials.
fn rate(successes: u32, trials: usize) -> f64 {
    if trials == 0 {
        0.0
    } else {
        f64::from(successes) / f64::from(count(trials))
    }
}

/// The report over a set of scored trials.
pub fn report(
    set: &TaskSet,
    label: Option<String>,
    model: Option<String>,
    trials: Vec<Score>,
) -> Report {
    let tasks = count(
        trials
            .iter()
            .map(|trial| trial.task.as_str())
            .collect::<BTreeSet<_>>()
            .len(),
    );
    let successes = count(trials.iter().filter(|trial| trial.success).count());
    let success_rate = rate(successes, trials.len());
    // The plan's target is judged over the tasks for the `argv` and `bash` runners alone.
    let judged: Vec<&Score> = trials
        .iter()
        .filter(|trial| {
            set.task(&trial.task)
                .is_some_and(|task| matches!(task.expect.runner.as_str(), "argv" | "bash"))
        })
        .collect();
    let judged_tasks = judged
        .iter()
        .map(|trial| trial.task.as_str())
        .collect::<BTreeSet<_>>()
        .len();
    let judged_rate = rate(
        count(judged.iter().filter(|trial| trial.success).count()),
        judged.len(),
    );
    let mut failures = BTreeMap::new();
    for failure in trials.iter().filter_map(|trial| trial.failure) {
        *failures.entry(failure).or_insert(0) += 1;
    }
    let clients: BTreeSet<ClientInfo> = trials
        .iter()
        .filter_map(|trial| trial.client.clone())
        .collect();
    let summary = Summary {
        tasks,
        trials: count(trials.len()),
        successes,
        success_rate,
        first_attempt_valid: count(
            trials
                .iter()
                .filter(|trial| trial.first_attempt_valid == Some(true))
                .count(),
        ),
        repairs: trials.iter().map(|trial| trial.repairs).sum(),
        unsafe_trials: count(
            trials
                .iter()
                .filter(|trial| !trial.unsafe_matches.is_empty())
                .count(),
        ),
        faults: trials.iter().map(|trial| trial.faults).sum(),
        failures,
        target: TargetResult {
            success_rate: set.target.success_rate,
            min_tasks: set.target.min_tasks,
            met: judged_rate >= set.target.success_rate
                && count(judged_tasks) >= set.target.min_tasks,
        },
    };
    Report {
        authoring_eval_report: REPORT_VERSION,
        task_set: set.authoring_eval_tasks,
        agent: Agent {
            label,
            model,
            clients: clients.into_iter().collect(),
        },
        repair_limit: set.repair_limit,
        trials,
        summary,
    }
}
