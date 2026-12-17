//! Running the task set against a real agent: the opt-in `make eval` target
//! (`spec/testing/authoring-eval.md`, Running against an agent).
//!
//! The agent command is the person's, run through `/bin/sh -c` as the person. The MCP server it
//! starts is [`serve`]: `overcoil mcp` with a recorder. The harness enrolls, approves, registers,
//! previews and runs nothing; afterwards it archives, as the same client, the proposals the
//! agent created, which is that client's own unapproved proposal.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use super::drive::Session;
use super::report::{Report, report};
use super::score::{Score, score, written};
use super::tasks::{Task, TaskSet};
use super::transcript::Transcript;
use crate::commands::mcp::McpBackend;
use crate::{CLI_VERSION, Streams};

/// The variable naming the prompt file.
pub const PROMPT_FILE_VARIABLE: &str = "OVERCOIL_EVAL_PROMPT_FILE";
/// The variable naming the MCP server configuration file.
pub const MCP_CONFIG_VARIABLE: &str = "OVERCOIL_EVAL_MCP_CONFIG";
/// The name the MCP configuration gives the server.
pub const SERVER_NAME: &str = "overcoil";
/// How long a stopped agent's process group has between `SIGTERM` and `SIGKILL`.
const STOP_GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(100);

/// Serves MCP on the streams as the named client, recording every message to `transcript` as
/// JSON Lines, until stdin ends.
pub fn serve(
    support: Result<PathBuf, String>,
    client: String,
    transcript: &Path,
    streams: &mut Streams<'_>,
) -> i32 {
    let sink = match File::create(transcript) {
        Ok(file) => file,
        Err(error) => {
            let _ = writeln!(
                streams.stderr,
                "overcoil-eval serve: {}: {error}",
                transcript.display()
            );
            return 1;
        }
    };
    let mut session =
        Session::new(McpBackend::new(support, client, None)).with_sink(Box::new(sink));
    let mut reader = BufReader::new(&mut *streams.stdin);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(error) => {
                let _ = writeln!(streams.stderr, "overcoil-eval serve: stdin: {error}");
                return 1;
            }
        }
        let answers = session.exchange(&String::from_utf8_lossy(&line));
        for log in session.backend_mut().take_logs() {
            let _ = writeln!(streams.stderr, "overcoil-eval serve: {log}");
        }
        for answer in answers {
            let written = serde_json::to_writer(&mut *streams.stdout, &answer)
                .map_err(std::io::Error::other)
                .and_then(|()| streams.stdout.write_all(b"\n"))
                .and_then(|()| streams.stdout.flush());
            if written.is_err() {
                return 0;
            }
        }
    }
}

/// What a live run needs from the person.
#[derive(Debug, Clone)]
pub struct Options {
    /// The agent command line, run through `/bin/sh -c`.
    pub agent_command: String,
    /// The enrolled MCP client the server acts as.
    pub client: String,
    /// The root the agent is asked to write in.
    pub root: String,
    pub label: Option<String>,
    pub model: Option<String>,
    pub trials: u32,
    /// The tasks to run; all of them when empty.
    pub tasks: Vec<String>,
    /// Where prompts, transcripts, agent output and the report go.
    pub out: PathBuf,
    pub time_limit: Duration,
    /// The `overcoil-eval` executable the MCP configuration starts as the server.
    pub server_program: PathBuf,
}

/// How the agent command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentEnd {
    Exited(ExitStatus),
    /// It ran past the time limit and its process group was stopped.
    TimedOut,
}

/// The MCP client configuration a trial's agent reads: one server, started as
/// `overcoil-eval serve` for the client, recording to `transcript`.
pub fn mcp_config(server_program: &Path, client: &str, transcript: &Path) -> Value {
    json!({
        "mcpServers": {
            SERVER_NAME: {
                "command": server_program,
                "args": ["serve", "--client", client, "--transcript", transcript],
            }
        }
    })
}

/// Signals every process in a group through the shell's `kill`, so this crate makes no system
/// call and the same syntax works wherever `/bin/sh` is POSIX.
fn signal_group(group: u32, signal: &str) {
    let _ = Command::new("/bin/sh")
        .args([
            "-c",
            "kill -s \"$0\" -- \"-$1\"",
            signal,
            &group.to_string(),
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn wait_until(child: &mut Child, deadline: Instant) -> std::io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        std::thread::sleep(POLL);
    }
}

/// An agent command running in its own process group. Its time limit starts counting when
/// [`StartedAgent::end_within`] is called, which [`run_agent`] does as soon as the command has
/// started.
#[derive(Debug)]
pub struct StartedAgent {
    child: Child,
    group: u32,
}

/// Starts the agent command in its own process group, in `workdir`, with the person's
/// environment plus the two variables, writing its streams into `output`.
pub fn start_agent(
    command: &str,
    workdir: &Path,
    prompt_file: &Path,
    mcp_config_file: &Path,
    output: &Path,
) -> std::io::Result<StartedAgent> {
    let stdout = File::create(output.join("agent-stdout.txt"))?;
    let stderr = File::create(output.join("agent-stderr.txt"))?;
    let child = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(workdir)
        .env(PROMPT_FILE_VARIABLE, prompt_file)
        .env(MCP_CONFIG_VARIABLE, mcp_config_file)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0)
        .spawn()?;
    let group = child.id();
    Ok(StartedAgent { child, group })
}

impl StartedAgent {
    /// Waits for the command to end, and stops its group once it has or once `time_limit` has
    /// passed from now.
    pub fn end_within(mut self, time_limit: Duration) -> std::io::Result<AgentEnd> {
        let end = match wait_until(&mut self.child, Instant::now() + time_limit)? {
            Some(status) => AgentEnd::Exited(status),
            None => {
                signal_group(self.group, "TERM");
                if wait_until(&mut self.child, Instant::now() + STOP_GRACE)?.is_none() {
                    signal_group(self.group, "KILL");
                    self.child.wait()?;
                }
                AgentEnd::TimedOut
            }
        };
        // Whatever the command left in its group, such as a server it started, ends with it.
        signal_group(self.group, "TERM");
        Ok(end)
    }
}

/// Runs the agent command in its own process group, in `workdir`, with the person's
/// environment plus the two variables, and stops the group once the command ends or the time
/// limit passes.
pub fn run_agent(
    command: &str,
    workdir: &Path,
    prompt_file: &Path,
    mcp_config_file: &Path,
    output: &Path,
    time_limit: Duration,
) -> std::io::Result<AgentEnd> {
    start_agent(command, workdir, prompt_file, mcp_config_file, output)?.end_within(time_limit)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos())
}

/// Archives, as the client, every proposal the transcript shows the agent created or updated,
/// at the revision it last wrote. Returns what couldn't be archived.
pub fn archive(
    support: Result<PathBuf, String>,
    client: &str,
    transcript: &Transcript,
) -> Vec<String> {
    let proposals = written(transcript);
    if proposals.is_empty() {
        return Vec::new();
    }
    let mut session = Session::new(McpBackend::new(support, client.to_owned(), None));
    session.initialize(json!({"name": "overcoil-eval", "version": CLI_VERSION}));
    let mut problems = Vec::new();
    for (id, revision) in proposals {
        let answer = session.call(
            "proposal_archive",
            json!({
                "command": id,
                "expected_revision": revision,
                "request_id": format!("eval-archive-{id}-{}", now_nanos()),
            }),
        );
        if answer.pointer("/result/isError") != Some(&Value::Bool(false)) {
            problems.push(format!("{id}: {answer}"));
        }
    }
    problems
}

/// Why a live run couldn't go on.
#[derive(Debug)]
pub enum LiveError {
    UnknownTask(String),
    Io(PathBuf, std::io::Error),
    Score(String),
}

impl std::fmt::Display for LiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownTask(id) => write!(f, "the task set has no task {id}"),
            Self::Io(path, error) => write!(f, "{}: {error}", path.display()),
            Self::Score(error) => write!(f, "a transcript couldn't be scored: {error}"),
        }
    }
}

impl std::error::Error for LiveError {}

fn io<T>(path: &Path, result: std::io::Result<T>) -> Result<T, LiveError> {
    result.map_err(|error| LiveError::Io(path.to_owned(), error))
}

fn write_json(path: &Path, value: &impl serde::Serialize) -> Result<(), LiveError> {
    let mut text = serde_json::to_string_pretty(value)
        .map_err(|error| LiveError::Io(path.to_owned(), std::io::Error::other(error)))?;
    text.push('\n');
    io(path, fs::write(path, text))
}

/// Runs one trial: prompt, configuration, the agent, the transcript, its score and the archive.
fn trial(
    options: &Options,
    support: &Result<PathBuf, String>,
    set: &TaskSet,
    task: &Task,
    number: u32,
    log: &mut dyn Write,
) -> Result<Score, LiveError> {
    let dir = options.out.join(&task.id).join(number.to_string());
    io(&dir, fs::create_dir_all(&dir))?;
    let prompt_file = dir.join("prompt.txt");
    io(
        &prompt_file,
        fs::write(&prompt_file, set.prompt(task, &options.root)),
    )?;
    let lines = dir.join("transcript.jsonl");
    let config_file = dir.join("mcp.json");
    write_json(
        &config_file,
        &mcp_config(&options.server_program, &options.client, &lines),
    )?;
    let workdir = std::env::temp_dir().join(format!(
        "overcoil-eval-{}-{}-{number}",
        std::process::id(),
        task.id
    ));
    let _ = fs::remove_dir_all(&workdir);
    io(&workdir, fs::create_dir_all(&workdir))?;
    let end = run_agent(
        &options.agent_command,
        &workdir,
        &prompt_file,
        &config_file,
        &dir,
        options.time_limit,
    );
    let _ = fs::remove_dir_all(&workdir);
    let end = io(&dir, end)?;
    let recorded = fs::read_to_string(&lines).unwrap_or_default();
    let transcript = Transcript::from_lines(&task.id, Some(number), &recorded)
        .map_err(|error| LiveError::Score(format!("{}: {error}", lines.display())))?;
    write_json(&dir.join("transcript.json"), &transcript)?;
    let scored = score(set, &transcript).map_err(|error| LiveError::Score(error.to_string()))?;
    let problems = archive(support.clone(), &options.client, &transcript);
    let outcome = match scored.failure {
        None => "success".to_owned(),
        Some(failure) => serde_json::to_value(failure)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default(),
    };
    let ended = match end {
        AgentEnd::Exited(status) => format!("agent exited with {status}"),
        AgentEnd::TimedOut => "agent stopped at the time limit".to_owned(),
    };
    let _ = writeln!(log, "{} trial {number}: {outcome} ({ended})", task.id);
    for problem in problems {
        let _ = writeln!(log, "{} trial {number}: not archived: {problem}", task.id);
    }
    Ok(scored)
}

/// Runs every selected task for every trial and writes `report.json` to the output directory.
pub fn run(
    options: &Options,
    support: Result<PathBuf, String>,
    set: &TaskSet,
    log: &mut dyn Write,
) -> Result<Report, LiveError> {
    let mut selected = Vec::new();
    if options.tasks.is_empty() {
        selected.extend(set.tasks.iter());
    } else {
        for id in &options.tasks {
            selected.push(
                set.task(id)
                    .ok_or_else(|| LiveError::UnknownTask(id.clone()))?,
            );
        }
    }
    io(&options.out, fs::create_dir_all(&options.out))?;
    // The server the agent starts runs in the agent's own directory, so every path it is given
    // is absolute.
    let options = Options {
        out: io(&options.out, fs::canonicalize(&options.out))?,
        ..options.clone()
    };
    let mut scores = Vec::new();
    for task in selected {
        for number in 1..=options.trials.max(1) {
            scores.push(trial(&options, &support, set, task, number, log)?);
        }
    }
    let report = report(set, options.label.clone(), options.model.clone(), scores);
    write_json(&options.out.join("report.json"), &report)?;
    Ok(report)
}
