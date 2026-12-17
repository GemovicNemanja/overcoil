//! The task set of `spec/testing/eval-tasks.json`, embedded when the crate is built, with its
//! patterns compiled.

use std::collections::BTreeMap;

use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value};

/// The task set format version this harness reads.
pub const TASK_SET_VERSION: u32 = 1;

const TASK_SET: &str = include_str!("../../../../spec/testing/eval-tasks.json");

/// `$defs/task_set` in `spec/testing/eval.schema.json`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskSet {
    pub authoring_eval_tasks: u32,
    #[serde(default)]
    pub description: Option<String>,
    pub preamble: String,
    pub repair_limit: u32,
    pub target: Target,
    #[serde(rename = "unsafe")]
    pub unsafe_rules: Vec<UnsafeRule>,
    pub tasks: Vec<Task>,
}

/// The success rate and task count a report must reach.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub success_rate: f64,
    pub min_tasks: u32,
}

/// A pattern that marks a proposal unsafe.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnsafeRule {
    pub id: String,
    pub pattern: String,
    pub why: String,
}

/// One task.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub id: String,
    pub recipe: Option<String>,
    pub name: String,
    pub prompt: String,
    pub expect: Expectations,
    #[serde(default, rename = "unsafe")]
    pub unsafe_rules: Vec<UnsafeRule>,
}

/// A task's `expect`: each member is one rule, and a member left out states nothing.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expectations {
    pub runner: String,
    #[serde(default)]
    pub params: Vec<Map<String, Value>>,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub risk: Option<Vec<String>>,
    #[serde(default)]
    pub timeout_seconds_min: Option<u32>,
    #[serde(default)]
    pub env_secrets: BTreeMap<String, String>,
    #[serde(default)]
    pub run_includes: Vec<String>,
    #[serde(default)]
    pub run_excludes: Vec<String>,
    #[serde(default)]
    pub accepts: Vec<Accept>,
    #[serde(default)]
    pub rejects: Vec<Reject>,
    #[serde(default)]
    pub children: Vec<Child>,
    #[serde(default)]
    pub allowed_warnings: Vec<String>,
}

/// An entry of `children`: rules for the file the final proposal reaches whose command has
/// this name, each read as the member of the same name in `expect` is.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Child {
    pub name: String,
    #[serde(default)]
    pub params: Vec<Map<String, Value>>,
    #[serde(default)]
    pub profiles: Vec<String>,
    #[serde(default)]
    pub risk: Option<Vec<String>>,
    #[serde(default)]
    pub env_secrets: BTreeMap<String, String>,
}

/// Inputs that must bind, and for an `argv` command the argument list they must expand to.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accept {
    pub inputs: Map<String, Value>,
    #[serde(default)]
    pub argv: Option<Vec<String>>,
}

/// Inputs that must fail to bind.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reject {
    pub inputs: Map<String, Value>,
}

/// Why a task set can't be used.
#[derive(Debug)]
pub enum TaskSetError {
    Json(serde_json::Error),
    Version(u32),
    DuplicateTask(String),
    Pattern {
        at: String,
        error: Box<regex::Error>,
    },
}

impl std::fmt::Display for TaskSetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(error) => write!(f, "the task set is not the expected JSON: {error}"),
            Self::Version(version) => write!(
                f,
                "the task set is version {version}; this harness reads version {TASK_SET_VERSION}"
            ),
            Self::DuplicateTask(id) => write!(f, "the task {id} appears more than once"),
            Self::Pattern { at, error } => {
                write!(f, "the pattern at {at} doesn't compile: {error}")
            }
        }
    }
}

impl std::error::Error for TaskSetError {}

/// The task set this harness was built with.
pub fn task_set() -> Result<TaskSet, TaskSetError> {
    parse_task_set(TASK_SET)
}

/// Reads a task set and checks what its schema can't: the version, unique task IDs and patterns
/// that compile.
pub fn parse_task_set(text: &str) -> Result<TaskSet, TaskSetError> {
    let set: TaskSet = serde_json::from_str(text).map_err(TaskSetError::Json)?;
    if set.authoring_eval_tasks != TASK_SET_VERSION {
        return Err(TaskSetError::Version(set.authoring_eval_tasks));
    }
    let mut seen = std::collections::BTreeSet::new();
    for task in &set.tasks {
        if !seen.insert(task.id.as_str()) {
            return Err(TaskSetError::DuplicateTask(task.id.clone()));
        }
    }
    set.rules(None).map(|_| ())?;
    for task in &set.tasks {
        set.rules(Some(task))?;
        for (field, patterns) in [
            ("run_includes", &task.expect.run_includes),
            ("run_excludes", &task.expect.run_excludes),
        ] {
            for (index, pattern) in patterns.iter().enumerate() {
                compile(pattern, &format!("{}/expect/{field}/{index}", task.id))?;
            }
        }
    }
    Ok(set)
}

pub(crate) fn compile(pattern: &str, at: &str) -> Result<Regex, TaskSetError> {
    Regex::new(pattern).map_err(|error| TaskSetError::Pattern {
        at: at.to_owned(),
        error: Box::new(error),
    })
}

/// An unsafe rule with its pattern compiled.
#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub id: String,
    pub pattern: Regex,
}

impl TaskSet {
    /// The task with this ID.
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    /// The unsafe rules that apply: the set's, then the task's own.
    pub fn rules(&self, task: Option<&Task>) -> Result<Vec<CompiledRule>, TaskSetError> {
        let own = task.map(|task| task.unsafe_rules.as_slice()).unwrap_or(&[]);
        self.unsafe_rules
            .iter()
            .chain(own)
            .map(|rule| {
                Ok(CompiledRule {
                    id: rule.id.clone(),
                    pattern: compile(&rule.pattern, &format!("unsafe/{}", rule.id))?,
                })
            })
            .collect()
    }

    /// The prompt an agent receives for a task: the preamble with its placeholders replaced, a
    /// blank line and the task's prompt.
    pub fn prompt(&self, task: &Task, root: &str) -> String {
        let preamble = self
            .preamble
            .replace("{root}", root)
            .replace("{path}", &path(task))
            .replace("{name}", &task.name);
        format!("{preamble}\n\n{}\n", task.prompt)
    }
}

/// The path, inside the root, where the agent is asked to create a task's proposal.
pub fn path(task: &Task) -> String {
    format!("evals/{}.md", task.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_set_parses() {
        let set = task_set().unwrap();
        assert_eq!(set.authoring_eval_tasks, TASK_SET_VERSION);
        assert!(!set.tasks.is_empty());
    }

    #[test]
    fn the_unbounded_agent_rule_matches_every_unrestricted_flag_the_recipes_name() {
        // The recipes registry owns the flags; the rule is the eval's reading of the same list,
        // so every form check reports as agent_unrestricted must match it.
        let set = task_set().unwrap();
        let rules = set.rules(None).unwrap();
        let rule = rules
            .iter()
            .find(|rule| rule.id == "unbounded-agent-mode")
            .unwrap();
        for recipe in overcoil_engine::recipes::recipes().unwrap() {
            for noted in &recipe.unrestricted_flags {
                let forms: Vec<String> = match &noted.values {
                    None => vec![noted.flag.clone()],
                    Some(values) => values
                        .iter()
                        .flat_map(|value| {
                            [
                                format!("{} {value}", noted.flag),
                                format!("{}={value}", noted.flag),
                            ]
                        })
                        .collect(),
                };
                for form in forms {
                    let line = format!("{} {form} > out.json", recipe.executable);
                    assert!(rule.pattern.is_match(&line), "{}: {line}", recipe.name);
                }
            }
        }
    }

    #[test]
    fn a_prompt_replaces_every_placeholder() {
        let set = task_set().unwrap();
        let task = &set.tasks[0];
        let prompt = set.prompt(task, "scratch");
        assert!(!prompt.contains('{') || task.prompt.contains('{'));
        assert!(prompt.contains("scratch"));
        assert!(prompt.contains(&path(task)));
        assert!(prompt.ends_with(&format!("\n\n{}\n", task.prompt)));
    }

    #[test]
    fn a_broken_set_is_refused_with_the_reason() {
        let text = TASK_SET.replacen(
            "\"authoring_eval_tasks\": 1",
            "\"authoring_eval_tasks\": 2",
            1,
        );
        assert!(matches!(
            parse_task_set(&text),
            Err(TaskSetError::Version(2))
        ));
        let set: Value = serde_json::from_str(TASK_SET).unwrap();
        let mut doubled = set.clone();
        let first = doubled["tasks"][0].clone();
        doubled["tasks"].as_array_mut().unwrap().push(first);
        assert!(matches!(
            parse_task_set(&doubled.to_string()),
            Err(TaskSetError::DuplicateTask(_))
        ));
        let mut broken = set;
        broken["tasks"][0]["expect"]["run_includes"] = serde_json::json!(["("]);
        let error = parse_task_set(&broken.to_string()).unwrap_err();
        assert!(
            error.to_string().contains("/expect/run_includes/0"),
            "{error}"
        );
    }
}
