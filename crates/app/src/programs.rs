//! The programs the app starts itself: Fix with's login shell and version probe, `/usr/bin/open`
//! for a press, and Connect's downloader and vendor installer
//! (`spec/decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md`).
//!
//! Each runs code the person's own files or a vendor's server choose: a login shell reads startup
//! files any process of the person's can write, a program found on that shell's `PATH` is
//! whatever sits there, the downloader reads its own configuration file and the installer is a
//! script fetched from the network. So every one starts with its responsibility disclaimed:
//! macOS's privacy checks judge the program itself, never `Overcoil.app`, and Overcoil's Full Disk
//! Access reaches none of it or anything it starts. Where the disclaim call is missing nothing
//! starts, and the launch fails as a program that couldn't start does.
//!
//! A disclaimed process is still judged by the application bundle holding the program it starts
//! as, or the interpreter its `#!` line names (decision 0025), so [`Disclaimed`] never starts a
//! program that [`starts_inside`] an application bundle Overcoil's team signed: the Codex app's
//! bundled program, found where Launch Services says the app is, could be a script that names
//! Overcoil's own Bash.
//!
//! Every start goes through [`Starter`], so a test sees exactly what each launch asks for;
//! [`Disclaimed`] is the one the app uses. Nothing is inherited: a [`Program`] states its whole
//! environment and its working directory, and [`inherited`] and [`working_directory`] give the
//! app's own where a launch keeps what a program started with the standard library would have had.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::Arc;

/// Where a started program's standard input comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// The null device.
    Null,
    /// A pipe whose write end [`Started::stdin`] holds.
    Piped,
}

/// Where a started program's standard error goes. Its standard output is always a pipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errors {
    /// A pipe whose read end [`Started::stderr`] holds.
    Piped,
    /// The null device.
    Discarded,
}

/// What to start, all of it stated: the program, its arguments, its working directory, its whole
/// environment and its standard input and error. It starts as the leader of a process group of
/// its own, with no other descriptor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub input: Input,
    pub errors: Errors,
}

/// A started process, as its starter tracks it.
pub trait Process: Send {
    /// Its exit status once it has ended, reaping it, or none while it runs.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>;
    /// Blocks until it ends and answers its exit status.
    fn wait(&mut self) -> io::Result<ExitStatus>;
    /// Ends it and every process in its group, unless it was already reaped.
    fn kill(&mut self);
}

/// A started program: the ends of its standard streams that weren't the null device, each taken
/// by whoever reads or writes it, and its process.
pub struct Started {
    pub stdin: Option<File>,
    pub stdout: Option<File>,
    pub stderr: Option<File>,
    process: Box<dyn Process>,
}

impl Started {
    pub fn new(
        stdin: Option<File>,
        stdout: File,
        stderr: Option<File>,
        process: Box<dyn Process>,
    ) -> Self {
        Self {
            stdin,
            stdout: Some(stdout),
            stderr,
            process,
        }
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.process.try_wait()
    }

    pub fn wait(&mut self) -> io::Result<ExitStatus> {
        self.process.wait()
    }

    pub fn kill(&mut self) {
        self.process.kill();
    }
}

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Started").finish_non_exhaustive()
    }
}

/// Starts the app's programs. An error starts nothing.
pub trait Starter: Send + Sync {
    fn start(&self, program: &Program) -> io::Result<Started>;
}

/// Starts each program with its responsibility disclaimed, through the macOS adapter's
/// `posix_spawn`; where the disclaim call is missing it refuses with `Unsupported` and starts
/// nothing. Elsewhere no process has a responsible process for a privacy check to judge, and the
/// standard library starts it in a group of its own.
#[derive(Debug, Clone, Copy, Default)]
pub struct Disclaimed;

impl Disclaimed {
    /// The starter the app's launches share.
    pub fn shared() -> Arc<dyn Starter> {
        Arc::new(Self)
    }
}

#[cfg(target_os = "macos")]
impl Starter for Disclaimed {
    fn start(&self, program: &Program) -> io::Result<Started> {
        use overcoil_platform_macos::spawn;
        if starts_inside(&program.executable, &program.cwd, &signed_by_own_team) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "a program that starts from inside Overcoil would carry its Full Disk Access",
            ));
        }
        let started = spawn::spawn_disclaimed_with(
            &program.executable,
            &program.args,
            &program.cwd,
            &program.env,
            match program.input {
                Input::Null => spawn::Input::Null,
                Input::Piped => spawn::Input::Piped,
            },
            match program.errors {
                Errors::Piped => spawn::Errors::Piped,
                Errors::Discarded => spawn::Errors::Discarded,
            },
        )?;
        Ok(Started::new(
            started.stdin.map(File::from),
            File::from(started.stdout),
            started.stderr.map(File::from),
            Box::new(Spawned {
                pid: started.pid,
                reaped: None,
            }),
        ))
    }
}

/// Whether the application bundle at `bundle` is signed by the team this process's own signature
/// names. A bundle whose signature can't be read, or a process that can't tell its own team, as an
/// ad-hoc build can't, answers true, so a bundle no check could judge counts as Overcoil's.
#[cfg(target_os = "macos")]
fn signed_by_own_team(bundle: &Path) -> bool {
    use overcoil_platform_macos::peer;
    static OWN: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(own) = OWN.get_or_init(|| peer::own_signing_info().ok().and_then(|own| own.team))
    else {
        return true;
    };
    match peer::file_code(bundle) {
        Ok(code) => code.signing.team.as_deref() == Some(own.as_str()),
        Err(_) => true,
    }
}

/// A process the macOS adapter started, which leads its own group.
#[cfg(target_os = "macos")]
struct Spawned {
    pid: u32,
    reaped: Option<ExitStatus>,
}

#[cfg(target_os = "macos")]
impl Process for Spawned {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        use std::os::unix::process::ExitStatusExt;
        if self.reaped.is_none() {
            self.reaped =
                overcoil_platform_macos::spawn::try_wait(self.pid)?.map(ExitStatus::from_raw);
        }
        Ok(self.reaped)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        use std::os::unix::process::ExitStatusExt;
        if let Some(status) = self.reaped {
            return Ok(status);
        }
        let status = ExitStatus::from_raw(overcoil_platform_macos::spawn::wait(self.pid)?);
        self.reaped = Some(status);
        Ok(status)
    }

    fn kill(&mut self) {
        // Once reaped, the process ID may name another process's group.
        if self.reaped.is_none() {
            let _ = overcoil_platform_macos::spawn::kill_group(self.pid);
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Starter for Disclaimed {
    fn start(&self, program: &Program) -> io::Result<Started> {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let mut child = std::process::Command::new(&program.executable)
            .args(&program.args)
            .current_dir(&program.cwd)
            .env_clear()
            .envs(&program.env)
            .stdin(match program.input {
                Input::Null => Stdio::null(),
                Input::Piped => Stdio::piped(),
            })
            .stdout(Stdio::piped())
            .stderr(match program.errors {
                Errors::Piped => Stdio::piped(),
                Errors::Discarded => Stdio::null(),
            })
            .process_group(0)
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .map(|end| File::from(std::os::fd::OwnedFd::from(end)));
        let stderr = child
            .stderr
            .take()
            .map(|end| File::from(std::os::fd::OwnedFd::from(end)));
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("the started process has no output pipe"));
        };
        Ok(Started::new(
            stdin,
            File::from(std::os::fd::OwnedFd::from(stdout)),
            stderr,
            Box::new(Child {
                child,
                reaped: false,
            }),
        ))
    }
}

/// A process the standard library started in a group of its own.
#[cfg(not(target_os = "macos"))]
struct Child {
    child: std::process::Child,
    reaped: bool,
}

#[cfg(not(target_os = "macos"))]
impl Process for Child {
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        self.reaped |= status.is_some();
        Ok(status)
    }

    fn wait(&mut self) -> io::Result<ExitStatus> {
        let status = self.child.wait()?;
        self.reaped = true;
        Ok(status)
    }

    fn kill(&mut self) {
        if self.reaped {
            return;
        }
        use std::process::{Command, Stdio};
        // The whole group, so a process the program left doesn't hold its pipes open.
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &format!("-{}", self.child.id())])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = self.child.kill();
    }
}

/// Whether `program`, started from `cwd`, would start from inside an application bundle `own`
/// says Overcoil's team signed: the program with its links resolved, or the interpreter its `#!`
/// line names, lies below a folder named `<something>.app` that `own` answers true for. A program
/// or an interpreter that can't be resolved or read answers true, so one nothing could place never
/// starts. The rule is condition 6 of a run without approval (`spec/policy/approval.md`).
pub fn starts_inside(program: &Path, cwd: &Path, own: &dyn Fn(&Path) -> bool) -> bool {
    let Ok(resolved) = std::fs::canonicalize(program) else {
        return true;
    };
    if in_bundle(&resolved, own) {
        return true;
    }
    match interpreter(&resolved, cwd) {
        Ok(None) => false,
        Ok(Some(named)) => {
            std::fs::canonicalize(named).map_or(true, |named| in_bundle(&named, own))
        }
        Err(_) => true,
    }
}

/// Whether a folder above `path` is an application bundle `own` answers true for.
fn in_bundle(path: &Path, own: &dyn Fn(&Path) -> bool) -> bool {
    path.ancestors().skip(1).any(|ancestor| {
        ancestor
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.len() > ".app".len() && name.to_ascii_lowercase().ends_with(".app")
            })
            && own(ancestor)
    })
}

/// The interpreter a script's `#!` line names, read from its first bytes, or none for a file that
/// doesn't start with one; one named relatively is taken against `cwd`, as the kernel looks it up.
fn interpreter(program: &Path, cwd: &Path) -> io::Result<Option<PathBuf>> {
    use std::io::Read;
    let mut head = Vec::with_capacity(512);
    File::open(program)?.take(512).read_to_end(&mut head)?;
    let Some(line) = head.strip_prefix(b"#!") else {
        return Ok(None);
    };
    let line = line.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let named: Vec<u8> = line
        .iter()
        .copied()
        .skip_while(|byte| *byte == b' ' || *byte == b'\t')
        .take_while(|byte| !matches!(byte, b' ' | b'\t' | b'\r'))
        .collect();
    if named.is_empty() {
        return Ok(None);
    }
    let named = PathBuf::from(String::from_utf8_lossy(&named).into_owned());
    Ok(Some(if named.is_absolute() {
        named
    } else {
        cwd.join(named)
    }))
}

/// This process's environment: every variable whose name and value are text, which is what a
/// program the standard library started would inherit.
pub fn inherited() -> BTreeMap<String, String> {
    std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// This process's working directory, or `/` when it can't be read.
pub fn working_directory() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// Starts `program` and waits for it to end, reading and dropping whatever it prints so a full
/// pipe never stops it, and answers its exit status.
pub fn status(starter: &dyn Starter, program: &Program) -> io::Result<ExitStatus> {
    let mut started = starter.start(program)?;
    drop(started.stdin.take());
    for stream in [started.stdout.take(), started.stderr.take()]
        .into_iter()
        .flatten()
    {
        std::thread::spawn(move || {
            let mut stream = stream;
            let _ = io::copy(&mut stream, &mut io::sink());
        });
    }
    started.wait()
}
