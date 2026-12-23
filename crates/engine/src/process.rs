//! The runner both `argv` and `bash` commands start through: spawns the prepared invocation with
//! the built environment as the leader of a process group of its own, drains both output streams
//! as they arrive, stops the group when the run is cancelled or times out, and reports what the
//! process did and nothing about what the task achieved (`ARCHITECTURE.md` §5.5, §5.6, §7.1).
//! [`crate::bash`] turns a `bash` block into an invocation this runner starts.
//!
//! The spawn and the calls on a process group are system calls, so they sit behind [`Groups`]:
//! the runtime's platform module implements it, and the engine stays safe code. So does the spawn
//! of a run without approval, which the platform starts with its responsibility disclaimed
//! ([`DisclaimedSpawn`], `spec/decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md`).

use std::collections::BTreeMap;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::capture::{Capture, FLUSH_DELAY, Piece, Stream, Summary};
use crate::environment;
use crate::redact::Redaction;

/// How long a group that was asked to end has before it is forced to, unless the run's own stop
/// grace says otherwise (`ARCHITECTURE.md` §5.6).
pub const STOP_GRACE: Duration = Duration::from_secs(2);

/// How often the runner looks whether a stopping group still holds a process.
const GROUP_POLL: Duration = Duration::from_millis(10);

/// Everything a spawn needs. The environment is the whole environment: nothing is inherited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
}

/// A signal the runner sends to a whole process group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupSignal {
    /// Asks every process in the group to end: `SIGTERM`.
    Terminate,
    /// Ends every process in the group: `SIGKILL`.
    Kill,
}

/// Where a started process's standard error goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errors {
    /// A pipe whose read end [`Spawned`] holds, as for a run.
    Piped,
    /// The null device, for a helper process whose standard error nothing reads.
    Discarded,
}

/// The calls the runner makes to start a run's process and on its process group
/// (`spec/environment/baseline.md`). The group's ID is the process ID of the process the runner
/// started.
pub trait Groups: Send + Sync {
    /// Starts the invocation as the leader of a new session, which makes it the leader of a new
    /// process group with no controlling terminal, with exactly the invocation's environment,
    /// standard input on the null device, standard output on the pipe [`Spawned`] holds and
    /// standard error where `errors` says. An error starts nothing.
    fn spawn(&self, invocation: &Invocation, errors: Errors) -> io::Result<Spawned>;
    /// Sends `signal` to every process in the group.
    fn signal(&self, group: u32, signal: GroupSignal) -> io::Result<()>;
    /// Whether any process, a zombie included, is still in the group. The kernel may still
    /// report a group for a moment after its last process was reaped, so a caller that needs the
    /// group empty polls, as [`stop_group`] does.
    fn occupied(&self, group: u32) -> bool;
}

/// A process the platform started: its ID, which is also its group ID, the read ends of its
/// standard output and of its standard error, none when that went to the null device, and how to
/// wait for it.
pub struct Spawned {
    pub pid: u32,
    pub stdout: OwnedFd,
    pub stderr: Option<OwnedFd>,
    /// Blocks until the process ends and answers its status. The runner calls it once, on a
    /// blocking thread.
    pub wait: Box<dyn FnOnce() -> io::Result<ExitStatus> + Send>,
}

impl Spawned {
    /// A process the standard library started from [`standard_command`]; one whose standard
    /// output isn't piped is killed, reaped and an error.
    pub fn from_child(mut child: std::process::Child) -> io::Result<Self> {
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("the started process has no output pipe"));
        };
        Ok(Self {
            pid: child.id(),
            stdout: stdout.into(),
            stderr: child.stderr.take().map(OwnedFd::from),
            wait: Box::new(move || child.wait()),
        })
    }
}

/// The standard library's command for `invocation`, set up as [`Groups::spawn`] starts it but for
/// the new session: its arguments, working directory and exactly its environment, standard input
/// on the null device, standard output piped and standard error where `errors` says. A
/// [`Groups`] that starts processes through the standard library adds the session or group and
/// hands the child to [`Spawned::from_child`].
pub fn standard_command(invocation: &Invocation, errors: Errors) -> std::process::Command {
    let mut command = std::process::Command::new(&invocation.executable);
    command
        .args(&invocation.args)
        .current_dir(&invocation.cwd)
        .env_clear()
        .envs(&invocation.env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(match errors {
            Errors::Piped => Stdio::piped(),
            Errors::Discarded => Stdio::null(),
        });
    command
}

impl std::fmt::Debug for Spawned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Spawned")
            .field("pid", &self.pid)
            .finish_non_exhaustive()
    }
}

/// Starts a run's process with its responsibility disclaimed, so macOS judges it as its own
/// responsible process (`spec/policy/approval.md`, commands that need no approval). The process
/// starts as [`Groups::spawn`] starts it with [`Errors::Piped`], and with no other descriptor. An
/// error starts nothing.
pub trait DisclaimedSpawn: Send + Sync {
    fn spawn(&self, invocation: &Invocation) -> io::Result<Spawned>;
}

/// What supervises one run: the calls on its process group, its timeout, how long a group asked
/// to end has before it is forced to, the grace period after that, the cancellation request,
/// which is `true` once the run is cancelled, the runtime's stop, which is `true` once the
/// runtime stops, and for a run without approval the disclaimed spawn that starts it.
#[derive(Clone)]
pub struct Supervision {
    pub groups: Arc<dyn Groups>,
    pub timeout: Duration,
    /// Between the request to end and the forced end: a service's `stop_grace_seconds`, and the
    /// settings file's `runs.stop_grace_seconds` for every other run
    /// (`spec/environment/baseline.md`, Stopping a run).
    pub kill_after: Duration,
    /// How long the runner waits for the group to empty after the forced end, and then reads a
    /// stream a process that left the group still holds open.
    pub grace: Duration,
    pub cancel: watch::Receiver<bool>,
    /// The runtime stops: the group is asked to end as a cancellation asks it, and forced once
    /// `grace` has passed, whatever `kill_after` is, so every run's group is forced at the same
    /// bound (`spec/environment/baseline.md`, Stopping a run).
    pub shutdown: watch::Receiver<bool>,
    /// Starts the run disclaimed; none starts it through [`Groups::spawn`], under the runtime's
    /// own responsibility.
    pub disclaimed: Option<Arc<dyn DisclaimedSpawn>>,
}

impl std::fmt::Debug for Supervision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervision")
            .field("timeout", &self.timeout)
            .field("kill_after", &self.kill_after)
            .field("grace", &self.grace)
            .field("cancelled", &*self.cancel.borrow())
            .field("shutting_down", &*self.shutdown.borrow())
            .field("disclaimed", &self.disclaimed.is_some())
            .finish_non_exhaustive()
    }
}

/// Why the runner began stopping the group before its process ended on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    /// The run was cancelled.
    Cancelled,
    /// The run reached its timeout.
    TimedOut,
    /// The runtime stopped.
    Shutdown,
}

/// What the runner reports while the process runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The process exists.
    Started { pid: u32 },
    /// Output pieces, in the order the runner captured them across both streams.
    Output(Vec<(Stream, Piece)>),
    /// The process exited, as the runner observed it, before what it left in its group is
    /// stopped; output its group wrote may still follow.
    Exited,
}

/// The engine's observation of the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub exit_code: Option<i64>,
    pub signal: Option<String>,
    pub spawn_error: Option<String>,
    pub duration_ms: u64,
    pub stdout: Summary,
    pub stderr: Summary,
    /// Set when the runner began stopping the group before the process ended, and why. A
    /// cancellation or the runtime's stop that arrived before the spawn sets it with no process
    /// started.
    pub stopped: Option<Stopped>,
}

impl Outcome {
    fn without_process(
        started: Instant,
        spawn_error: Option<String>,
        stopped: Option<Stopped>,
    ) -> Self {
        Self {
            exit_code: None,
            signal: None,
            spawn_error,
            duration_ms: elapsed_ms(started),
            stdout: Summary::default(),
            stderr: Summary::default(),
            stopped,
        }
    }
}

/// Spawns the invocation, sends events as they happen, and returns once the process has exited,
/// its group holds no process and both streams have ended. A spawn failure is an outcome, not an
/// error: the run ended without a process, and `spawn_error` says why.
///
/// Each stream is redacted of `redaction`'s values before capture sees it, and a captured byte
/// waits at most [`FLUSH_DELAY`] before it is sent, apart from bytes redaction holds back and the
/// last part of a stream past its first half, which is known only when the stream ends.
///
/// The group is stopped when the run is cancelled, when it reaches its timeout, when the runtime
/// stops, and when the process exits leaving others in its group. Stopping sends
/// [`GroupSignal::Terminate`], then [`GroupSignal::Kill`] once `kill_after` passes with a process
/// left, or once `grace` passes when the runtime stops, and waits for the
/// group to empty for at most one grace period after that. Output is drained throughout; a stream still
/// held open once the group is empty, by a process that left the group, is read for at most one
/// more grace period and then closed.
pub async fn run(
    invocation: Invocation,
    events: mpsc::Sender<Event>,
    mut supervision: Supervision,
    redaction: Redaction,
) -> Outcome {
    let started = Instant::now();
    if let Err(error) = environment::check_composed(&invocation.env) {
        return Outcome::without_process(
            started,
            Some(format!(
                "the run was stopped before a process started: {error}"
            )),
            None,
        );
    }
    if *supervision.cancel.borrow() {
        return Outcome::without_process(started, None, Some(Stopped::Cancelled));
    }
    if *supervision.shutdown.borrow() {
        return Outcome::without_process(started, None, Some(Stopped::Shutdown));
    }
    let spawned = match &supervision.disclaimed {
        Some(spawner) => spawner.spawn(&invocation),
        None => supervision.groups.spawn(&invocation, Errors::Piped),
    };
    let started_child = spawned
        .map_err(|error| error.to_string())
        .and_then(|spawned| watch_spawned(spawned, &supervision.groups));
    let (mut child, stdout, stderr) = match started_child {
        Ok(started) => started,
        Err(error) => return Outcome::without_process(started, Some(error), None),
    };
    let group = child.pid;
    // A receiver that went away stops nothing: the process is already running and its outcome is
    // still recorded by the caller that awaits this future.
    let _ = events.send(Event::Started { pid: group }).await;
    let exits = events.clone();
    let (piece_tx, mut piece_rx) = mpsc::channel::<(Stream, Piece)>(64);
    let (summary_tx, mut summary_rx) = mpsc::channel::<(Stream, Summary)>(2);
    let (close_tx, close_rx) = watch::channel(false);
    let drains = vec![
        tokio::spawn(drain(
            Stream::Stdout,
            stdout,
            redaction.clone(),
            close_rx.clone(),
            piece_tx.clone(),
            summary_tx.clone(),
        )),
        tokio::spawn(drain(
            Stream::Stderr,
            stderr,
            redaction,
            close_rx,
            piece_tx,
            summary_tx,
        )),
    ];
    let forward = tokio::spawn(async move {
        let mut batch = Vec::new();
        while let Some(piece) = piece_rx.recv().await {
            batch.push(piece);
            while let Ok(more) = piece_rx.try_recv() {
                batch.push(more);
            }
            let sent = events.send(Event::Output(std::mem::take(&mut batch))).await;
            if sent.is_err() {
                // Keep draining so the child never blocks on a full pipe.
                while piece_rx.recv().await.is_some() {}
                return;
            }
        }
    });
    let mut stop = Stop::new(
        Arc::clone(&supervision.groups),
        group,
        supervision.kill_after,
        supervision.grace,
    );
    let (status, stopped) = supervise(&mut child, &mut stop, &mut supervision).await;
    let _ = exits.send(Event::Exited).await;
    drop(exits);
    stop.empty_group(&mut supervision.shutdown).await;
    // Every process of the group has ended, so its pipes close unless a process that left the
    // group holds one. Such a stream is read for one more grace period, then closed.
    finish_drains(drains, supervision.grace, &close_tx).await;
    let _ = forward.await;
    let mut stdout = Summary::default();
    let mut stderr = Summary::default();
    while let Some((stream, summary)) = summary_rx.recv().await {
        match stream {
            Stream::Stdout => stdout = summary,
            Stream::Stderr => stderr = summary,
        }
    }
    let duration_ms = elapsed_ms(started);
    match status {
        Ok(status) => Outcome {
            exit_code: status.code().map(i64::from),
            signal: status.signal().map(signal_name),
            spawn_error: None,
            duration_ms,
            stdout,
            stderr,
            stopped,
        },
        Err(error) => Outcome {
            exit_code: None,
            signal: None,
            spawn_error: Some(error.to_string()),
            duration_ms,
            stdout,
            stderr,
            stopped,
        },
    }
}

type Output = Box<dyn AsyncRead + Unpin + Send>;

/// The process a run or a helper started, waited for on a blocking thread. When it is dropped
/// before the process ends, its group is killed.
struct Running {
    pid: u32,
    exit: JoinHandle<io::Result<ExitStatus>>,
    reaped: bool,
    groups: Arc<dyn Groups>,
}

impl Running {
    fn new(
        pid: u32,
        wait: Box<dyn FnOnce() -> io::Result<ExitStatus> + Send>,
        groups: &Arc<dyn Groups>,
    ) -> Self {
        Self {
            pid,
            exit: tokio::task::spawn_blocking(wait),
            reaped: false,
            groups: Arc::clone(groups),
        }
    }

    /// Waits for the process to end. Cancel-safe, and called again only after a call that didn't
    /// finish.
    async fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = (&mut self.exit).await;
        self.reaped = true;
        status.unwrap_or_else(|error| Err(io::Error::other(error)))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.reaped && !self.exit.is_finished() {
            // The waiting thread reaps it once it ends.
            let _ = self.groups.signal(self.pid, GroupSignal::Kill);
        }
    }
}

/// A pipe's read end, read asynchronously.
fn reader(fd: OwnedFd) -> io::Result<Output> {
    tokio::net::unix::pipe::Receiver::from_owned_fd(fd).map(|reader| Box::new(reader) as Output)
}

/// Watches a started process: its pipes are read asynchronously, and one that can't be is a
/// failure, which kills and reaps the process.
fn watch_spawned(
    spawned: Spawned,
    groups: &Arc<dyn Groups>,
) -> Result<(Running, Option<Output>, Option<Output>), String> {
    let Spawned {
        pid,
        stdout,
        stderr,
        wait,
    } = spawned;
    let running = Running::new(pid, wait, groups);
    // Dropping `running` on a failure kills the group.
    let stdout = reader(stdout).map_err(|error| error.to_string())?;
    let stderr = stderr
        .map(reader)
        .transpose()
        .map_err(|error| error.to_string())?;
    Ok((running, Some(stdout), stderr))
}

/// Waits for the process to exit, beginning the group's stop when the run is cancelled, its
/// timeout passes or the runtime stops, and forcing it once `kill_after` has passed, or `grace`
/// after the runtime's stop. The exit is looked at first, so a stop begins only while the process
/// has not been reaped and its group ID is still its own. A stop already begun keeps its reason
/// when the runtime stops, and is forced sooner.
async fn supervise(
    child: &mut Running,
    stop: &mut Stop,
    supervision: &mut Supervision,
) -> (io::Result<ExitStatus>, Option<Stopped>) {
    let deadline = Instant::now() + supervision.timeout;
    let mut stopped = None;
    let mut shutting_down = false;
    let status = loop {
        tokio::select! {
            biased;
            status = child.wait() => break status,
            () = until(stop.kill_at) => stop.force(),
            () = requested(&mut supervision.shutdown), if !shutting_down => {
                shutting_down = true;
                stopped.get_or_insert(Stopped::Shutdown);
                stop.hurry();
            }
            () = requested(&mut supervision.cancel), if stopped.is_none() => {
                stopped = Some(Stopped::Cancelled);
                stop.begin();
            }
            () = tokio::time::sleep_until(deadline), if stopped.is_none() => {
                stopped = Some(Stopped::TimedOut);
                stop.begin();
            }
        }
    };
    (status, stopped)
}

/// Ends once the request is made; never, when the requester went away without one.
async fn requested(cancel: &mut watch::Receiver<bool>) {
    if cancel.wait_for(|cancelled| *cancelled).await.is_err() {
        std::future::pending::<()>().await;
    }
}

/// Ends at `at`; never, without one.
async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending::<()>().await,
    }
}

/// One group's stop: the request to end, then the forced end once `kill_after` passes.
struct Stop {
    groups: Arc<dyn Groups>,
    group: u32,
    kill_after: Duration,
    grace: Duration,
    begun: bool,
    kill_at: Option<Instant>,
    forced_at: Option<Instant>,
}

impl Stop {
    fn new(groups: Arc<dyn Groups>, group: u32, kill_after: Duration, grace: Duration) -> Self {
        Self {
            groups,
            group,
            kill_after,
            grace,
            begun: false,
            kill_at: None,
            forced_at: None,
        }
    }

    /// Asks the group to end, once. A group that already emptied has nothing to signal.
    fn begin(&mut self) {
        if self.begun {
            return;
        }
        self.begun = true;
        let _ = self.groups.signal(self.group, GroupSignal::Terminate);
        self.kill_at = Some(Instant::now() + self.kill_after);
    }

    /// Asks the group to end unless it was asked already, and forces it once the grace period
    /// has passed, unless `kill_after` forces it sooner or it was forced already.
    fn hurry(&mut self) {
        self.begin();
        let soon = Instant::now() + self.grace;
        if let Some(at) = self.kill_at.as_mut() {
            *at = (*at).min(soon);
        }
    }

    fn force(&mut self) {
        self.kill_at = None;
        let _ = self.groups.signal(self.group, GroupSignal::Kill);
        self.forced_at = Some(Instant::now());
    }

    /// After the process exited: stops what is left of its group and waits until the group holds
    /// no process, for at most one grace period after the forced end. The runtime's stop forces it
    /// sooner, as it does while the process runs.
    async fn empty_group(&mut self, shutdown: &mut watch::Receiver<bool>) {
        let mut shutting_down = false;
        loop {
            if !self.groups.occupied(self.group) {
                return;
            }
            self.begin();
            let now = Instant::now();
            if self.kill_at.is_some_and(|at| now >= at) {
                self.force();
            }
            if self
                .forced_at
                .is_some_and(|forced| now >= forced + self.grace)
            {
                return;
            }
            tokio::select! {
                () = requested(shutdown), if !shutting_down => {
                    shutting_down = true;
                    self.hurry();
                }
                () = tokio::time::sleep(GROUP_POLL) => {}
            }
        }
    }
}

/// What a short helper process, such as a probe, printed on standard output before it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bounded {
    pub status: ExitStatus,
    /// At most one byte past the limit, so a caller can tell the output was cut.
    pub stdout: Vec<u8>,
}

/// Why [`run_bounded`] has nothing to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundedError {
    /// The process didn't start.
    Spawn(String),
    /// The process didn't end within the timeout; its group was stopped.
    TimedOut,
    /// Reading its output or waiting for it failed.
    Io(String),
}

/// Starts `invocation` through [`Groups::spawn`] with its standard error discarded, and reads
/// its standard output up to one byte past `limit` while waiting for it to end within `timeout`.
/// When it hasn't ended by then, and when it ended and left a process in its group, the group is
/// stopped as a run's is ([`stop_group`] with [`STOP_GRACE`]), so the call returns only once
/// nothing it started is left in the group.
pub async fn run_bounded(
    invocation: &Invocation,
    groups: Arc<dyn Groups>,
    timeout: Duration,
    limit: usize,
) -> Result<Bounded, BoundedError> {
    let Spawned {
        pid: group,
        stdout,
        wait,
        ..
    } = groups
        .spawn(invocation, Errors::Discarded)
        .map_err(|error| BoundedError::Spawn(error.to_string()))?;
    let mut child = Running::new(group, wait, &groups);
    // Dropping `child` on a failure kills the group.
    let stdout = reader(stdout).map_err(|error| BoundedError::Io(error.to_string()))?;
    let mut bytes = Vec::new();
    let finished = tokio::time::timeout(timeout, async {
        // One byte past the bound is enough to know the output was cut.
        let bound = u64::try_from(limit.saturating_add(1)).unwrap_or(u64::MAX);
        let read = stdout.take(bound).read_to_end(&mut bytes).await;
        // Closing the pipe before waiting lets a program with more to say end on its write.
        (read, child.wait().await)
    })
    .await;
    let (read, status) = match finished {
        Ok((read, status)) => {
            stop_group(Arc::clone(&groups), group, STOP_GRACE).await;
            (read, status)
        }
        Err(_) => {
            // The leader may still run: it is reaped while its group is stopped, so the group
            // can empty.
            let (_, _) = tokio::join!(
                stop_group(Arc::clone(&groups), group, STOP_GRACE),
                child.wait()
            );
            return Err(BoundedError::TimedOut);
        }
    };
    read.map_err(|error| BoundedError::Io(error.to_string()))?;
    let status = status.map_err(|error| BoundedError::Io(error.to_string()))?;
    Ok(Bounded {
        status,
        stdout: bytes,
    })
}

/// Stops a process group no runner supervises, the way a run's group is stopped: asks it to
/// end, forces it once `grace` passes with a process left, and returns once the group holds no
/// process or one grace period after the forced end. The runtime uses it for a group an earlier
/// runtime left running (`spec/environment/baseline.md`, Stopping a run), and [`run_bounded`] for
/// what a helper process leaves. Returns whether the
/// group was empty at the end.
pub async fn stop_group(groups: Arc<dyn Groups>, group: u32, grace: Duration) -> bool {
    let mut stop = Stop::new(Arc::clone(&groups), group, grace, grace);
    stop.empty_group(&mut watch::channel(false).1).await;
    !groups.occupied(group)
}

/// Waits at most `grace` for the drains to end, then asks the ones still reading to close and
/// waits for those. A handle that answered is removed before the next is awaited, with no wait
/// between the two, so when the grace period runs out only unfinished drains are left to close:
/// awaiting a handle again after it answered panics.
async fn finish_drains(
    mut drains: Vec<JoinHandle<()>>,
    grace: Duration,
    close: &watch::Sender<bool>,
) {
    let ended = tokio::time::timeout(grace, async {
        while let Some(drain) = drains.first_mut() {
            let _ = drain.await;
            drains.remove(0);
        }
    })
    .await;
    if ended.is_err() {
        let _ = close.send(true);
        for drain in drains {
            let _ = drain.await;
        }
    }
}

/// Reads one stream to its end, or until `close` asks it to stop, redacting it and sending pieces
/// as they complete, waiting head bytes once they have waited [`FLUSH_DELAY`], and the summary
/// last.
async fn drain(
    stream: Stream,
    reader: Option<Box<dyn AsyncRead + Unpin + Send>>,
    redaction: Redaction,
    mut close: watch::Receiver<bool>,
    pieces: mpsc::Sender<(Stream, Piece)>,
    summaries: mpsc::Sender<(Stream, Summary)>,
) {
    let mut redactor = redaction.redactor();
    let mut capture = Capture::new();
    if let Some(mut reader) = reader {
        let mut buffer = vec![0u8; 65_536];
        // When the oldest waiting head byte is due to be sent; none while nothing waits.
        let mut due: Option<Instant> = None;
        loop {
            let read = tokio::select! {
                read = reader.read(&mut buffer) => read,
                () = requested(&mut close) => break,
                () = until(due) => {
                    due = None;
                    if !send(stream, capture.flush(), &pieces).await {
                        return;
                    }
                    continue;
                }
            };
            match read {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut ready = Vec::new();
                    for segment in redactor.push(&buffer[..n]) {
                        ready.extend(capture.push(&segment.bytes, segment.redacted));
                    }
                    if !send(stream, ready, &pieces).await {
                        return;
                    }
                    if !capture.waiting() {
                        due = None;
                    } else if due.is_none() {
                        due = Some(Instant::now() + FLUSH_DELAY);
                    }
                }
            }
        }
    }
    let mut last = Vec::new();
    for segment in redactor.finish() {
        last.extend(capture.push(&segment.bytes, segment.redacted));
    }
    last.extend(capture.finish());
    if !send(stream, last, &pieces).await {
        return;
    }
    let _ = summaries.send((stream, capture.summary())).await;
}

/// Sends pieces in order; false once the receiver is gone.
async fn send(stream: Stream, ready: Vec<Piece>, pieces: &mpsc::Sender<(Stream, Piece)>) -> bool {
    for piece in ready {
        if pieces.send((stream, piece)).await.is_err() {
            return false;
        }
    }
    true
}

fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The conventional name of a signal number, or the number when it has no conventional name.
pub fn signal_name(signal: i32) -> String {
    let name = match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        4 => "SIGILL",
        5 => "SIGTRAP",
        6 => "SIGABRT",
        8 => "SIGFPE",
        9 => "SIGKILL",
        11 => "SIGSEGV",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        _ => return format!("signal {signal}"),
    };
    name.to_owned()
}

/// A [`Groups`] for this crate's unit tests.
#[cfg(test)]
pub(crate) mod testing {
    use std::io;
    use std::path::Path;
    use std::task::Poll;
    use std::time::Duration;

    use super::{Errors, GroupSignal, Groups, Invocation, Spawned, standard_command};

    /// The standard library's spawn with the process in a group of its own, and the group calls
    /// made through the shell's `kill` utility, so this crate makes no system call of its own.
    /// Every group a test signals is one of its own runs.
    pub struct ShellGroups;

    /// Starts the invocation through the standard library in a process group of its own.
    pub fn grouped(invocation: &Invocation, errors: Errors) -> io::Result<Spawned> {
        use std::os::unix::process::CommandExt;
        let mut command = standard_command(invocation, errors);
        command.process_group(0);
        Spawned::from_child(command.spawn()?)
    }

    impl Groups for ShellGroups {
        fn spawn(&self, invocation: &Invocation, errors: Errors) -> io::Result<Spawned> {
            grouped(invocation, errors)
        }

        fn signal(&self, group: u32, signal: GroupSignal) -> io::Result<()> {
            let name = match signal {
                GroupSignal::Terminate => "TERM",
                GroupSignal::Kill => "KILL",
            };
            if kill(name, &format!("-{group}")) {
                Ok(())
            } else {
                Err(io::Error::other("kill found no process"))
            }
        }

        fn occupied(&self, group: u32) -> bool {
            kill("0", &format!("-{group}"))
        }
    }

    /// Keep the pipe open until the group is signalled. If the shell exits first, the
    /// orphaned child can still answer kill -0 until the system reaps it. A second wait
    /// after the interrupted wait reaps the child without signalling it from the script.
    pub const HANGING_PROBE: &str = r#"trap 'wait' TERM
sleep 30 &
echo $! > "${0%/*}/child.pid"
wait
"#;

    /// The process ID a test's process wrote to `file` with `echo`, once the whole line is there.
    pub fn written_pid(file: &Path) -> Option<String> {
        let text = std::fs::read_to_string(file).ok()?;
        text.ends_with('\n').then(|| text.trim().to_owned())
    }

    /// Awaits `future`, whose first poll starts a process and arms a time bound, with the bound
    /// held until `ready` answers true, so what the bound stops is known to have started.
    ///
    /// The test's clock must start paused (`#[tokio::test(start_paused = true)]`). A paused
    /// clock moves only when the runtime idles, and the runtime can't idle while this blocks its
    /// thread, so no bound passes during the wait however slowly the process starts. The clock
    /// then runs in real time again and the bound passes as it would in a run. The wait itself
    /// ends in a panic only after a minute, a bound no test reaches.
    ///
    /// A future that finishes on its first poll started nothing for the bound to stop, as when
    /// its process failed to start, so that ends in a panic naming what it returned.
    pub async fn held_until<F>(future: F, mut ready: impl FnMut() -> bool) -> F::Output
    where
        F: Future<Output: std::fmt::Debug>,
    {
        let mut future = std::pin::pin!(future);
        let first = std::future::poll_fn(|cx| Poll::Ready(future.as_mut().poll(cx))).await;
        if let Poll::Ready(output) = first {
            panic!("finished on its first poll, so nothing was started to hold: {output:?}");
        }
        let waited = std::time::Instant::now();
        while !ready() {
            assert!(
                waited.elapsed() < Duration::from_secs(60),
                "the process never became ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        tokio::time::resume();
        future.await
    }

    /// `kill -s <signal> -- <target>`, the form POSIX gives for a negative, process group target.
    pub fn kill(signal: &str, target: &str) -> bool {
        assert!(
            !matches!(target, "0" | "-0" | "1" | "-1"),
            "a test signals only its own processes"
        );
        std::process::Command::new("/bin/sh")
            .args([
                "-c",
                "kill -s \"$1\" -- \"$2\" 2>/dev/null",
                "sh",
                signal,
                target,
            ])
            .status()
            .is_ok_and(|status| status.success())
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{ShellGroups, grouped, held_until, kill, written_pid};
    use super::*;

    fn invocation(args: &[&str]) -> Invocation {
        let mut env = BTreeMap::new();
        env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
        env.insert("OC_CANARY".to_owned(), "present".to_owned());
        Invocation {
            executable: PathBuf::from("/bin/sh"),
            args: ["-c"]
                .iter()
                .chain(args)
                .map(|arg| (*arg).to_owned())
                .collect(),
            cwd: std::env::temp_dir(),
            env,
        }
    }

    fn alive(pid: &str) -> bool {
        kill("0", pid)
    }

    /// Whether a process still exists once it has had time to be reaped by its new parent.
    fn survives(pid: &str) -> bool {
        for _ in 0..200 {
            if !alive(pid) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        true
    }

    const GRACE: Duration = Duration::from_millis(300);

    fn supervision(timeout: Duration) -> (Supervision, watch::Sender<bool>) {
        let (cancel, receiver) = watch::channel(false);
        (
            Supervision {
                groups: Arc::new(ShellGroups),
                timeout,
                kill_after: GRACE,
                grace: GRACE,
                cancel: receiver,
                // The runtime never stops here unless a test asks it to; with the sender gone,
                // nothing ever asks.
                shutdown: watch::channel(false).1,
                disclaimed: None,
            },
            cancel,
        )
    }

    /// A disclaimed spawn for tests: the standard library's spawn with the child in a group of
    /// its own, handing its pipes over as the platform's does, and counting its spawns.
    #[derive(Default)]
    struct Disclaiming {
        spawns: std::sync::atomic::AtomicUsize,
        refuse: bool,
    }

    impl DisclaimedSpawn for Disclaiming {
        fn spawn(&self, invocation: &Invocation) -> io::Result<Spawned> {
            if self.refuse {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "no disclaim here",
                ));
            }
            self.spawns
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            grouped(invocation, Errors::Piped)
        }
    }

    fn disclaimed(
        timeout: Duration,
        spawner: Arc<Disclaiming>,
    ) -> (Supervision, watch::Sender<bool>) {
        let (mut supervision, cancel) = supervision(timeout);
        supervision.disclaimed = Some(spawner);
        (supervision, cancel)
    }

    #[tokio::test]
    async fn a_disclaimed_run_is_started_by_the_disclaimed_spawn_and_observed_like_any_other() {
        let spawner = Arc::new(Disclaiming::default());
        let (supervision, _cancel) = disclaimed(Duration::from_secs(30), Arc::clone(&spawner));
        let (outcome, events) = collect_with(
            invocation(&["printf out; printf err >&2; exit 3"]),
            supervision,
        )
        .await;
        assert_eq!(spawner.spawns.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(outcome.exit_code, Some(3));
        assert_eq!(outcome.spawn_error, None);
        assert_eq!(output_of(&events, Stream::Stdout), b"out");
        assert_eq!(output_of(&events, Stream::Stderr), b"err");
        assert!(matches!(events.first(), Some(Event::Started { .. })));
    }

    #[tokio::test]
    async fn a_disclaimed_spawn_that_fails_starts_nothing_and_is_a_spawn_failure() {
        let spawner = Arc::new(Disclaiming {
            refuse: true,
            ..Disclaiming::default()
        });
        let (supervision, _cancel) = disclaimed(Duration::from_secs(30), spawner);
        let (outcome, events) = collect_with(invocation(&["exit 0"]), supervision).await;
        assert_eq!(outcome.exit_code, None);
        assert!(
            outcome
                .spawn_error
                .is_some_and(|error| error.contains("no disclaim"))
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, Event::Started { .. }))
        );
    }

    #[tokio::test]
    async fn a_cancelled_disclaimed_run_has_its_group_stopped() {
        let spawner = Arc::new(Disclaiming::default());
        let (supervision, cancel) = disclaimed(Duration::from_secs(30), spawner);
        let (tx, mut rx) = mpsc::channel(16);
        let runner = tokio::spawn(run(
            invocation(&["/bin/sleep 30 & wait"]),
            tx,
            supervision,
            Redaction::none(),
        ));
        while let Some(event) = rx.recv().await {
            if matches!(event, Event::Started { .. }) {
                break;
            }
        }
        cancel.send(true).unwrap();
        while rx.recv().await.is_some() {}
        let outcome = runner.await.unwrap();
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert!(outcome.signal.is_some());
    }

    async fn collect(invocation: Invocation) -> (Outcome, Vec<Event>) {
        let (supervision, _cancel) = supervision(Duration::from_secs(30));
        collect_with(invocation, supervision).await
    }

    async fn collect_with(
        invocation: Invocation,
        supervision: Supervision,
    ) -> (Outcome, Vec<Event>) {
        collect_redacted(invocation, supervision, Redaction::none()).await
    }

    async fn collect_redacted(
        invocation: Invocation,
        supervision: Supervision,
        redaction: Redaction,
    ) -> (Outcome, Vec<Event>) {
        let (tx, mut rx) = mpsc::channel(16);
        let runner = tokio::spawn(run(invocation, tx, supervision, redaction));
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        (runner.await.unwrap(), events)
    }

    /// A private directory for one test's process ID files.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-process-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Waits until the command has written every named file, and returns their contents.
    async fn pids(dir: &std::path::Path, names: &[&str]) -> Vec<String> {
        for _ in 0..400 {
            let read: Vec<String> = names
                .iter()
                .filter_map(|name| std::fs::read_to_string(dir.join(name)).ok())
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
                .collect();
            if read.len() == names.len() {
                return read;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the command never wrote {names:?}");
    }

    fn group_of(pid: &str) -> String {
        let out = std::process::Command::new("/bin/ps")
            .args(["-o", "pgid=", "-p", pid])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    fn in_dir(script: &str, dir: &std::path::Path) -> Invocation {
        let mut invocation = invocation(&[script]);
        invocation
            .env
            .insert("DIR".to_owned(), dir.to_string_lossy().into_owned());
        invocation
    }

    /// A leader that starts a child, which starts a grandchild, each writing its process ID.
    const FAMILY: &str = "echo $$ > \"$DIR/leader\"; \
         /bin/sh -c 'echo $$ > \"$DIR/child\"; /bin/sh -c \"echo \\$\\$ > \\\"$DIR/grandchild\\\"; exec /bin/sleep 30\" & wait' & \
         wait";

    fn output_of(events: &[Event], stream: Stream) -> Vec<u8> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Output(pieces) => Some(pieces),
                Event::Started { .. } | Event::Exited => None,
            })
            .flatten()
            .filter(|(s, _)| *s == stream)
            .filter_map(|(_, piece)| match piece {
                Piece::Data { bytes, .. } => Some(bytes.clone()),
                Piece::Gap { .. } => None,
            })
            .flatten()
            .collect()
    }

    #[tokio::test]
    async fn captures_both_streams_and_the_exit_code() {
        let (outcome, events) = collect(invocation(&["printf out; printf err >&2; exit 3"])).await;
        assert!(matches!(events.first(), Some(Event::Started { .. })));
        assert_eq!(output_of(&events, Stream::Stdout), b"out");
        assert_eq!(output_of(&events, Stream::Stderr), b"err");
        assert_eq!(outcome.exit_code, Some(3));
        assert_eq!(outcome.signal, None);
        assert_eq!(outcome.spawn_error, None);
        assert_eq!(outcome.stdout.total_bytes, 3);
        assert_eq!(outcome.stderr.total_bytes, 3);
    }

    #[tokio::test]
    async fn the_environment_is_exactly_what_was_built_and_stdin_is_empty() {
        // The test process itself holds HOME, PATH and whatever cargo set; none of it may reach
        // the child.
        assert!(std::env::var_os("PATH").is_some());
        let (outcome, events) = collect(invocation(&[
            "env | sort; \
             if { : 3<&0; } 2>/dev/null; then echo fd0-open; else echo fd0-closed; fi; \
             if [ -t 0 ] || read -r _ 2>/dev/null; then echo stdin-input; else echo stdin-empty; fi",
        ]))
        .await;
        let out = String::from_utf8(output_of(&events, Stream::Stdout)).unwrap();
        // The shell adds its own bookkeeping variables to what it was given; they are the
        // shell's, not the environment the runner built.
        let lines: Vec<&str> = out
            .lines()
            .filter(|line| {
                !["PWD=", "OLDPWD=", "SHLVL=", "_="]
                    .iter()
                    .any(|shell_own| line.starts_with(shell_own))
            })
            .collect();
        assert_eq!(
            lines,
            [
                "OC_CANARY=present",
                "PATH=/usr/bin:/bin",
                "fd0-open",
                "stdin-empty"
            ],
            "the child saw a variable it was not built with: {out}"
        );
        assert_eq!(outcome.exit_code, Some(0));
    }

    /// `spec/environment/baseline.md`: an `argv` command that reads standard input reads end of
    /// file at once. `cat` with no argument copies standard input to standard output until end
    /// of file, so it ends with nothing written; with descriptor 0 closed it would fail instead.
    #[tokio::test]
    async fn an_argv_command_reading_stdin_reads_end_of_file() {
        let mut invocation = invocation(&[]);
        invocation.executable = PathBuf::from("/bin/cat");
        invocation.args = Vec::new();
        let (outcome, events) =
            tokio::time::timeout(std::time::Duration::from_secs(30), collect(invocation))
                .await
                .expect("cat ends at the end of its input instead of waiting");
        assert_eq!(outcome.spawn_error, None);
        assert_eq!(outcome.exit_code, Some(0), "{outcome:?}");
        assert_eq!(output_of(&events, Stream::Stdout), b"");
        assert_eq!(output_of(&events, Stream::Stderr), b"");
    }

    #[tokio::test]
    async fn a_signal_is_reported_by_name() {
        let (outcome, _) = collect(invocation(&["kill -9 $$"])).await;
        assert_eq!(outcome.exit_code, None);
        assert_eq!(outcome.signal.as_deref(), Some("SIGKILL"));
    }

    #[tokio::test]
    async fn a_name_nothing_may_set_stops_the_run_before_a_process_exists() {
        let marker = std::env::temp_dir().join(format!(
            "overcoil-engine-process-marker-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&marker);
        let mut invocation = invocation(&["touch \"$MARKER\""]);
        invocation
            .env
            .insert("MARKER".to_owned(), marker.to_string_lossy().into_owned());
        invocation
            .env
            .insert("BASH_ENV".to_owned(), "/dev/null".to_owned());
        let (outcome, events) = collect(invocation).await;
        assert!(events.is_empty(), "no process started");
        assert_eq!(outcome.exit_code, None);
        assert!(
            outcome
                .spawn_error
                .as_deref()
                .is_some_and(|error| error.contains("BASH_ENV")),
            "{outcome:?}"
        );
        assert!(!marker.exists(), "the command never ran");
    }

    #[tokio::test]
    async fn a_spawn_failure_is_an_outcome() {
        let mut invocation = invocation(&[]);
        invocation.executable = PathBuf::from("/nonexistent/overcoil-engine-test");
        let (outcome, events) = collect(invocation).await;
        assert!(events.is_empty());
        assert!(outcome.spawn_error.is_some());
        assert_eq!(outcome.exit_code, None);
    }

    #[tokio::test]
    async fn a_cancellation_stops_the_children_and_grandchildren() {
        let dir = scratch("cancel");
        let (supervision, cancel) = supervision(Duration::from_secs(30));
        let runner = tokio::spawn(collect_with(in_dir(FAMILY, &dir), supervision));
        let family = pids(&dir, &["leader", "child", "grandchild"]).await;
        for pid in &family {
            assert_eq!(group_of(pid), family[0], "{pid} is in the leader's group");
        }
        cancel.send_replace(true);
        let (outcome, events) = runner.await.unwrap();
        assert!(
            matches!(events.first(), Some(Event::Started { pid }) if pid.to_string() == family[0])
        );
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert_eq!(outcome.signal.as_deref(), Some("SIGTERM"));
        assert_eq!(outcome.exit_code, None);
        for pid in &family {
            assert!(!survives(pid), "{pid} survived the cancellation");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_group_that_ignores_the_request_is_forced_after_the_grace_period() {
        let dir = scratch("ignore");
        let script = "trap '' TERM; echo $$ > \"$DIR/leader\"; \
             /bin/sh -c 'echo $$ > \"$DIR/child\"; while :; do /bin/sleep 0.05; done' & \
             while :; do /bin/sleep 0.05; done";
        let (supervision, cancel) = supervision(Duration::from_secs(30));
        let runner = tokio::spawn(collect_with(in_dir(script, &dir), supervision));
        let family = pids(&dir, &["leader", "child"]).await;
        let asked = std::time::Instant::now();
        cancel.send_replace(true);
        let (outcome, _) = runner.await.unwrap();
        assert!(
            asked.elapsed() >= GRACE,
            "forced only after the grace period"
        );
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert_eq!(outcome.signal.as_deref(), Some("SIGKILL"));
        for pid in &family {
            assert!(!survives(pid), "{pid} survived the forced end");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A service's stop grace: the group has `kill_after`, not the grace period, to end once it
    /// is asked to. The leader's handler takes a second, longer than the grace period and well
    /// inside `kill_after`, so it finishes and exits with its own code instead of being forced.
    #[tokio::test]
    async fn a_group_asked_to_end_has_kill_after_before_it_is_forced() {
        let dir = scratch("kill-after");
        let script = "trap '/bin/sleep 1; echo stopped; exit 7' TERM; echo $$ > \"$DIR/leader\"; \
             while :; do /bin/sleep 0.05; done";
        let (mut supervision, cancel) = supervision(Duration::from_secs(30));
        supervision.kill_after = Duration::from_secs(30);
        let runner = tokio::spawn(collect_with(in_dir(script, &dir), supervision));
        let leader = pids(&dir, &["leader"]).await;
        cancel.send_replace(true);
        let (outcome, events) = runner.await.unwrap();
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert_eq!(outcome.signal, None, "the handler was not forced");
        assert_eq!(outcome.exit_code, Some(7));
        assert_eq!(output_of(&events, Stream::Stdout), b"stopped\n");
        assert!(!survives(&leader[0]), "the leader survived");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The runtime's stop: the group is asked to end and forced once the grace period has passed,
    /// even for a service whose `kill_after` is far longer, so a stopping runtime has every group
    /// forced at one bound. The leader's handler outlasts the grace period, so it is forced.
    #[tokio::test]
    async fn the_runtime_stop_forces_the_group_after_the_grace_period_whatever_kill_after_is() {
        let dir = scratch("shutdown");
        let script = "trap '/bin/sleep 5; exit 7' TERM; echo $$ > \"$DIR/leader\"; \
             /bin/sh -c 'echo $$ > \"$DIR/child\"; while :; do /bin/sleep 0.05; done' & \
             while :; do /bin/sleep 0.05; done";
        let (mut supervision, _cancel) = supervision(Duration::from_secs(30));
        supervision.kill_after = Duration::from_secs(30);
        let (shutdown, receiver) = watch::channel(false);
        supervision.shutdown = receiver;
        let runner = tokio::spawn(collect_with(in_dir(script, &dir), supervision));
        let family = pids(&dir, &["leader", "child"]).await;
        let asked = std::time::Instant::now();
        shutdown.send_replace(true);
        let (outcome, _) = runner.await.unwrap();
        let took = asked.elapsed();
        assert!(took >= GRACE, "forced only after the grace period");
        assert!(
            took < Duration::from_secs(5),
            "forced at the grace period, not kill_after: {took:?}"
        );
        assert_eq!(outcome.stopped, Some(Stopped::Shutdown));
        assert_eq!(outcome.signal.as_deref(), Some("SIGKILL"));
        for pid in &family {
            assert!(!survives(pid), "{pid} survived the runtime's stop");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A cancellation under way keeps its reason when the runtime stops, and is forced at the
    /// grace period instead of its `kill_after`.
    #[tokio::test]
    async fn a_cancellation_under_way_keeps_its_reason_when_the_runtime_stops() {
        let dir = scratch("cancel-then-shutdown");
        let script = "trap '' TERM; echo $$ > \"$DIR/leader\"; while :; do /bin/sleep 0.05; done";
        let (mut supervision, cancel) = supervision(Duration::from_secs(30));
        supervision.kill_after = Duration::from_secs(30);
        let (shutdown, receiver) = watch::channel(false);
        supervision.shutdown = receiver;
        let runner = tokio::spawn(collect_with(in_dir(script, &dir), supervision));
        let leader = pids(&dir, &["leader"]).await;
        cancel.send_replace(true);
        tokio::time::sleep(GRACE).await;
        shutdown.send_replace(true);
        let (outcome, _) = tokio::time::timeout(Duration::from_secs(10), runner)
            .await
            .expect("forced at the grace period, not kill_after")
            .unwrap();
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert_eq!(outcome.signal.as_deref(), Some("SIGKILL"));
        assert!(!survives(&leader[0]), "the leader survived");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A group whose leader is gone and whose other process ignores the request to end: it empties
    /// only when forced, and records when that was.
    #[derive(Default)]
    struct Leftover {
        forced: std::sync::Mutex<Option<Instant>>,
    }

    impl Groups for Leftover {
        fn spawn(&self, _: &Invocation, _: Errors) -> io::Result<Spawned> {
            Err(io::Error::other("nothing starts here"))
        }

        fn signal(&self, _: u32, signal: GroupSignal) -> io::Result<()> {
            if signal == GroupSignal::Kill {
                *self.forced.lock().unwrap() = Some(Instant::now());
            }
            Ok(())
        }

        fn occupied(&self, _: u32) -> bool {
            self.forced.lock().unwrap().is_none()
        }
    }

    /// What an ended process left has the run's own grace, and the runtime's stop cuts it short:
    /// it is forced one grace period after the stop, or at its own time when that comes first.
    #[tokio::test(start_paused = true)]
    async fn what_a_process_left_is_forced_soon_once_the_runtime_stops() {
        let seconds = Duration::from_secs;
        for (stops_at, forced_at) in [(None, 20), (Some(5), 7), (Some(19), 20)] {
            let groups = Arc::new(Leftover::default());
            let began = Instant::now();
            let (stopping, mut shutdown) = watch::channel(false);
            let mut stop = Stop::new(groups.clone(), 1, seconds(20), seconds(2));
            let asks = async {
                if let Some(at) = stops_at {
                    tokio::time::sleep(seconds(at)).await;
                    stopping.send_replace(true);
                }
            };
            tokio::join!(stop.empty_group(&mut shutdown), asks);
            let took = groups.forced.lock().unwrap().unwrap() - began;
            assert!(
                took >= seconds(forced_at) && took < seconds(forced_at) + 2 * GROUP_POLL,
                "{stops_at:?}: forced after {took:?}"
            );
        }
    }

    /// A runtime already stopping starts no process.
    #[tokio::test]
    async fn a_stopping_runtime_starts_no_process() {
        let dir = scratch("shutdown-before");
        let (mut supervision, _cancel) = supervision(Duration::from_secs(30));
        let (_shutdown, receiver) = watch::channel(true);
        supervision.shutdown = receiver;
        let (outcome, events) =
            collect_with(in_dir("echo $$ > \"$DIR/leader\"", &dir), supervision).await;
        assert_eq!(outcome.stopped, Some(Stopped::Shutdown));
        assert_eq!(outcome.spawn_error, None);
        assert!(events.is_empty(), "{events:?}");
        assert!(!dir.join("leader").exists(), "no process started");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The timeout is held until the whole family has written its IDs, so the stop always finds
    /// the child and the grandchild in the group.
    #[tokio::test(start_paused = true)]
    async fn a_timeout_stops_the_group_and_is_reported() {
        let dir = scratch("timeout");
        let names = ["leader", "child", "grandchild"];
        let timeout = Duration::from_millis(300);
        let (supervision, _cancel) = supervision(timeout);
        let (tx, mut rx) = mpsc::channel(16);
        let started = std::time::Instant::now();
        let runner = held_until(
            run(in_dir(FAMILY, &dir), tx, supervision, Redaction::none()),
            || {
                names
                    .iter()
                    .all(|name| written_pid(&dir.join(name)).is_some())
            },
        );
        let (outcome, events) = tokio::join!(runner, async {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                events.push(event);
            }
            events
        });
        assert!(started.elapsed() >= timeout);
        assert_eq!(outcome.stopped, Some(Stopped::TimedOut));
        assert_eq!(outcome.signal.as_deref(), Some("SIGTERM"));
        let family: Vec<String> = names
            .iter()
            .map(|name| written_pid(&dir.join(name)).unwrap())
            .collect();
        assert!(
            matches!(events.first(), Some(Event::Started { pid }) if pid.to_string() == family[0])
        );
        for pid in &family {
            assert!(!survives(pid), "{pid} survived the timeout");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_cancellation_before_the_spawn_starts_nothing() {
        let dir = scratch("before");
        let (supervision, cancel) = supervision(Duration::from_secs(30));
        cancel.send_replace(true);
        let (outcome, events) = collect_with(in_dir(FAMILY, &dir), supervision).await;
        assert!(events.is_empty(), "no process started");
        assert_eq!(outcome.stopped, Some(Stopped::Cancelled));
        assert_eq!(
            (outcome.exit_code, outcome.signal, outcome.spawn_error),
            (None, None, None)
        );
        assert!(!dir.join("leader").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The process exits on its own and leaves a process in its group: the run still ends as the
    /// process did, and what it left is stopped before the runner returns.
    #[tokio::test]
    async fn what_an_exited_process_leaves_in_its_group_is_stopped() {
        let dir = scratch("leftover");
        let script = "/bin/sleep 30 >/dev/null 2>&1 & echo $! > \"$DIR/left\"; exit 0";
        let (supervision, _cancel) = supervision(Duration::from_secs(30));
        let (outcome, _) = collect_with(in_dir(script, &dir), supervision).await;
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.stopped, None);
        let left = pids(&dir, &["left"]).await;
        assert!(!survives(&left[0]), "the process left behind survived");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The exit is reported as the runner observes it, before what the process left in its
    /// group is stopped: the member left here ignores the request to end and writes only once
    /// the test has seen the exit, which arrives before that output. The leader exits only once
    /// the member ignores the request, which the stop sends as soon as the leader has exited.
    #[tokio::test]
    async fn the_exit_is_reported_before_what_the_process_left_is_stopped() {
        let dir = scratch("exited");
        let script = "/bin/sh -c 'trap \"\" TERM; : > \"$DIR/ignoring\"; \
             while [ ! -e \"$DIR/go\" ]; do /bin/sleep 0.01; done; echo late' & \
             while [ ! -e \"$DIR/ignoring\" ]; do /bin/sleep 0.01; done; exit 0";
        let (mut supervision, _cancel) = supervision(Duration::from_secs(30));
        supervision.kill_after = Duration::from_secs(30);
        let (tx, mut rx) = mpsc::channel(16);
        let runner = tokio::spawn(run(
            in_dir(script, &dir),
            tx,
            supervision,
            Redaction::none(),
        ));
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            if event == Event::Exited {
                std::fs::write(dir.join("go"), b"").unwrap();
            }
            events.push(event);
        }
        let outcome = runner.await.unwrap();
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.stopped, None);
        let exited = events
            .iter()
            .position(|event| *event == Event::Exited)
            .unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|event| **event == Event::Exited)
                .count(),
            1
        );
        assert!(output_of(&events[..exited], Stream::Stdout).is_empty());
        assert_eq!(output_of(&events[exited..], Stream::Stdout), b"late\n");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A group whose leader has gone and that no runner supervises, as a runtime that died
    /// leaves one: `stop_group` asks it to end, forces a member that ignores the request once the
    /// grace period passes, and reports the group empty. The group is one this test started.
    #[tokio::test]
    async fn a_group_no_runner_supervises_is_stopped() {
        let dir = scratch("unsupervised");
        let script = "trap '' TERM; /bin/sh -c 'trap \"\" TERM; echo $$ > \"$DIR/left\"; \
             while :; do /bin/sleep 0.05; done' >/dev/null 2>&1 & exit 0";
        let mut leader = invocation(&[script]);
        leader
            .env
            .insert("DIR".to_owned(), dir.display().to_string());
        let leader = ShellGroups.spawn(&leader, Errors::Discarded).unwrap();
        let group = leader.pid;
        assert!((leader.wait)().unwrap().success());
        let left = pids(&dir, &["left"]).await;
        assert!(alive(&left[0]), "the member outlives its leader");

        let started = Instant::now();
        assert!(stop_group(Arc::new(ShellGroups), group, GRACE).await);
        assert!(
            started.elapsed() >= GRACE,
            "the member ignored the request and was forced"
        );
        assert!(!survives(&left[0]), "the member survived");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A process that leaves the group escapes supervision (`ARCHITECTURE.md` section 5.6), but a pipe it
    /// holds open does not keep the run from ending: the stream is closed one grace period after
    /// the group empties.
    #[tokio::test]
    async fn a_pipe_held_by_a_process_that_left_the_group_is_closed() {
        let dir = scratch("escape");
        let script = "/usr/bin/perl -e 'setpgrp(0, 0); open(my $f, \">\", \"$ENV{DIR}/escaped\"); \
             print $f \"$$\\n\"; close($f); print \"held\\n\"; sleep 30' & \
             while [ ! -s \"$DIR/escaped\" ]; do /bin/sleep 0.05; done; echo done; exit 0";
        let (supervision, _cancel) = supervision(Duration::from_secs(30));
        let started = std::time::Instant::now();
        let (outcome, events) = collect_with(in_dir(script, &dir), supervision).await;
        let escaped = pids(&dir, &["escaped"]).await;
        let still_there = alive(&escaped[0]);
        // The test started it, so the test ends it.
        kill("KILL", &escaped[0]);
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the held pipe ended the wait"
        );
        assert!(
            still_there,
            "a process outside the group is never signalled"
        );
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.stopped, None);
        assert!(
            String::from_utf8(output_of(&events, Stream::Stdout))
                .unwrap()
                .contains("done")
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn signal_names() {
        assert_eq!(signal_name(15), "SIGTERM");
        assert_eq!(signal_name(40), "signal 40");
    }

    /// The pieces of every output event, in order.
    fn pieces_of(events: &[Event]) -> Vec<(Stream, Piece)> {
        events
            .iter()
            .filter_map(|event| match event {
                Event::Output(pieces) => Some(pieces.clone()),
                Event::Started { .. } | Event::Exited => None,
            })
            .flatten()
            .collect()
    }

    /// A drain reading from an in-memory pipe the test writes, with its pieces and summary.
    #[expect(clippy::type_complexity, reason = "a test's three channel ends")]
    fn drained(
        redaction: Redaction,
    ) -> (
        tokio::io::DuplexStream,
        mpsc::Receiver<(Stream, Piece)>,
        mpsc::Receiver<(Stream, Summary)>,
    ) {
        let (writer, reader) = tokio::io::duplex(1024);
        let (piece_tx, piece_rx) = mpsc::channel(64);
        let (summary_tx, summary_rx) = mpsc::channel(1);
        let (close_tx, close_rx) = watch::channel(false);
        tokio::spawn(async move {
            // The close request's sender lives as long as the drain, so it is never read as one.
            let _close = close_tx;
            drain(
                Stream::Stdout,
                Some(Box::new(reader)),
                redaction,
                close_rx,
                piece_tx,
                summary_tx,
            )
            .await;
        });
        (writer, piece_rx, summary_rx)
    }

    /// The next piece, or a failure once the drain has sent nothing for far longer than it may
    /// wait; on the virtual clock this costs no real time.
    async fn next(pieces: &mut mpsc::Receiver<(Stream, Piece)>) -> Option<(Stream, Piece)> {
        tokio::time::timeout(FLUSH_DELAY * 100, pieces.recv())
            .await
            .expect("a piece or the end within a hundred flush delays")
    }

    fn data(offset: u64, bytes: &[u8], redacted: bool) -> (Stream, Piece) {
        (
            Stream::Stdout,
            Piece::Data {
                offset,
                bytes: bytes.to_vec(),
                redacted,
            },
        )
    }

    /// The flush rule on the runtime's virtual clock: a write that is not
    /// followed by more is sent exactly one flush delay after it arrived, with the stream still
    /// open, and so is the next one.
    #[tokio::test(start_paused = true)]
    async fn a_quiet_stream_sends_a_small_write_after_the_flush_delay() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, mut pieces, mut summaries) = drained(Redaction::none());
        let written = Instant::now();
        writer.write_all(b"one").await.unwrap();
        assert_eq!(next(&mut pieces).await, Some(data(0, b"one", false)));
        assert_eq!(written.elapsed(), FLUSH_DELAY);
        let written = Instant::now();
        writer.write_all(b"two").await.unwrap();
        assert_eq!(next(&mut pieces).await, Some(data(3, b"two", false)));
        assert_eq!(written.elapsed(), FLUSH_DELAY);
        drop(writer);
        assert_eq!(next(&mut pieces).await, None);
        let (_, summary) = summaries.recv().await.unwrap();
        assert_eq!(summary.total_bytes, 6);
    }

    /// Writes closer together than the delay share one piece, and a stream that never pauses is
    /// still sent once its oldest waiting byte has waited the delay.
    #[tokio::test(start_paused = true)]
    async fn writes_within_the_delay_share_a_piece_and_a_busy_stream_still_flushes() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, mut pieces, _summaries) = drained(Redaction::none());
        // A write every 12 ms never leaves the stream quiet for the delay; the fifth write, at
        // 48 ms, is the last before the first byte has waited 50 ms.
        let step = FLUSH_DELAY * 6 / 25;
        for byte in b"abcdefgh" {
            writer.write_all(&[*byte]).await.unwrap();
            tokio::time::sleep(step).await;
        }
        assert_eq!(next(&mut pieces).await, Some(data(0, b"abcde", false)));
        drop(writer);
        assert_eq!(next(&mut pieces).await, Some(data(5, b"fgh", false)));
    }

    /// Bytes that could begin a known value are held back through a pause, however long, so a
    /// value written in two parts is still replaced whole; the flag marks the piece.
    #[tokio::test(start_paused = true)]
    async fn a_value_split_by_a_pause_is_redacted_whole() {
        use tokio::io::AsyncWriteExt;
        let (mut writer, mut pieces, mut summaries) =
            drained(Redaction::new(["fake-slot-value-1"]));
        writer.write_all(b"token=fake-slot").await.unwrap();
        assert_eq!(next(&mut pieces).await, Some(data(0, b"token=", false)));
        tokio::time::sleep(FLUSH_DELAY * 40).await;
        assert!(pieces.try_recv().is_err(), "the held part is not sent");
        writer.write_all(b"-value-1 done").await.unwrap();
        assert_eq!(
            next(&mut pieces).await,
            Some(data(6, b"[redacted] done", true))
        );
        drop(writer);
        assert_eq!(next(&mut pieces).await, None);
        let (_, summary) = summaries.recv().await.unwrap();
        assert_eq!(summary.total_bytes, 21, "counts the redacted stream");
    }

    /// Two drains as a run starts them, one on each stream, reading in-memory pipes the test
    /// writes, with the close request, their pieces and their summaries.
    #[expect(clippy::type_complexity, reason = "a test's drains and channels")]
    fn two_drains() -> (
        [tokio::io::DuplexStream; 2],
        Vec<JoinHandle<()>>,
        watch::Sender<bool>,
        mpsc::Receiver<(Stream, Piece)>,
        mpsc::Receiver<(Stream, Summary)>,
    ) {
        let (close, close_rx) = watch::channel(false);
        let (piece_tx, pieces) = mpsc::channel(64);
        let (summary_tx, summaries) = mpsc::channel(2);
        let (stdout_writer, stdout) = tokio::io::duplex(1024);
        let (stderr_writer, stderr) = tokio::io::duplex(1024);
        let drains = [(Stream::Stdout, stdout), (Stream::Stderr, stderr)]
            .into_iter()
            .map(|(stream, reader)| {
                tokio::spawn(drain(
                    stream,
                    Some(Box::new(reader)),
                    Redaction::none(),
                    close_rx.clone(),
                    piece_tx.clone(),
                    summary_tx.clone(),
                ))
            })
            .collect();
        (
            [stdout_writer, stderr_writer],
            drains,
            close,
            pieces,
            summaries,
        )
    }

    async fn summaries_of(summaries: &mut mpsc::Receiver<(Stream, Summary)>) -> Vec<(Stream, u64)> {
        let mut all = Vec::new();
        while let Some((stream, summary)) = summaries.recv().await {
            all.push((stream, summary.total_bytes));
        }
        all.sort_by_key(|(stream, _)| *stream == Stream::Stderr);
        all
    }

    /// The first drain's stream ends at once and the second's is held open past the grace
    /// period, as a process that left the group holds it: the first drain's handle has answered
    /// when the period runs out, so it is not awaited again; the second is closed and still
    /// keeps what was written and sends its summary. On the paused clock the period passes
    /// exactly, once nothing else can happen.
    #[tokio::test(start_paused = true)]
    async fn a_drain_that_ended_is_awaited_once_when_another_outlasts_the_grace_period() {
        use tokio::io::AsyncWriteExt;
        let ([stdout, mut stderr], drains, close, mut pieces, mut summaries) = two_drains();
        drop(stdout);
        stderr.write_all(b"held").await.unwrap();
        let started = Instant::now();
        finish_drains(drains, GRACE, &close).await;
        assert_eq!(started.elapsed(), GRACE);
        assert!(*close.borrow(), "the drain still reading was closed");
        let mut kept = Vec::new();
        while let Ok(piece) = pieces.try_recv() {
            kept.push(piece);
        }
        assert_eq!(
            kept,
            [(
                Stream::Stderr,
                Piece::Data {
                    offset: 0,
                    bytes: b"held".to_vec(),
                    redacted: false
                }
            )]
        );
        assert_eq!(
            summaries_of(&mut summaries).await,
            [(Stream::Stdout, 0), (Stream::Stderr, 4)]
        );
        drop(stderr);
    }

    /// Drains whose streams end within the grace period are waited for without the close.
    #[tokio::test(start_paused = true)]
    async fn drains_that_end_within_the_grace_period_are_not_closed() {
        let (writers, drains, close, _pieces, mut summaries) = two_drains();
        drop(writers);
        let started = Instant::now();
        finish_drains(drains, GRACE, &close).await;
        assert!(started.elapsed() < GRACE);
        assert!(!*close.borrow(), "nothing was left to close");
        assert_eq!(
            summaries_of(&mut summaries).await,
            [(Stream::Stdout, 0), (Stream::Stderr, 0)]
        );
    }

    /// The same rule on a real process: a small write is sent while the command still runs, in
    /// order before what it writes a second later. The pause is twenty flush delays, a generous
    /// bound for a loaded machine.
    #[tokio::test]
    async fn a_running_command_s_small_write_arrives_before_it_writes_again() {
        let (outcome, events) = collect(invocation(&["printf one; sleep 1; printf two"])).await;
        assert_eq!(outcome.exit_code, Some(0));
        let pieces = pieces_of(&events);
        assert_eq!(
            pieces,
            vec![data(0, b"one", false), data(3, b"two", false)],
            "two pieces, not one at the end"
        );
    }

    /// Known values never leave the runner: a fake secret in the environment, printed whole, in
    /// parts and to both streams, and a flood that truncates the stream around it, leave no copy
    /// in any piece, and a piece holding a marker says so.
    #[tokio::test]
    async fn known_values_never_reach_a_piece() {
        const FAKE: &str = "fake-secret-7f3a9c";
        let mut command = invocation(&[
            "printf 'a %s b\\n' \"$FAKE\"; printf '%s' fake-sec; sleep 0.2; printf 'ret-7f3a9c\\n'; \
             printf '%s' \"$FAKE\" >&2; head -c 1100000 /dev/zero | tr '\\0' x; printf '%s' \"$FAKE\"",
        ]);
        command.env.insert("FAKE".to_owned(), FAKE.to_owned());
        let (supervision, _cancel) = supervision(Duration::from_secs(30));
        let (outcome, events) =
            collect_redacted(command, supervision, Redaction::new([FAKE])).await;
        assert_eq!(outcome.exit_code, Some(0));
        let pieces = pieces_of(&events);
        for (_, piece) in &pieces {
            if let Piece::Data {
                bytes, redacted, ..
            } = piece
            {
                for part in [FAKE, "fake-sec", "ret-7f3a9c"] {
                    assert!(
                        !bytes.windows(part.len()).any(|w| w == part.as_bytes()),
                        "a piece holds {part}"
                    );
                }
                let holds_marker = bytes
                    .windows(crate::redact::MARKER.len())
                    .any(|w| w == crate::redact::MARKER);
                if holds_marker {
                    assert!(*redacted);
                }
            }
        }
        let out = output_of(&events, Stream::Stdout);
        assert!(out.starts_with(b"a [redacted] b\n[redacted]\n"));
        assert!(out.ends_with(b"x[redacted]"));
        assert!(outcome.stdout.truncated);
        assert_eq!(output_of(&events, Stream::Stderr), b"[redacted]");
        assert_eq!(outcome.stderr.total_bytes, 10);
    }
}
