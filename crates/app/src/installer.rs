//! Installing an agent host that isn't on this Mac with its vendor's official installer
//! (decision 0023), the step a host card's "Install Claude Code" runs before it connects the
//! host in the same press.
//!
//! Each vendor documents one non-interactive installer for macOS that needs no administrator
//! password and no other app: a shell script served over HTTPS, run as `curl -fsSL <url> | bash`
//! (Claude Code) or `| sh` (Codex). [`ProcessInstaller`] does the same in two steps so it can
//! tell a failed download from a failed install: the system's `curl` fetches the script into
//! memory, refusing anything but HTTPS for the address and every redirect and reading no
//! configuration file of its own, then the shell reads the script on its standard input, as the
//! pipe would feed it. Overcoil checks the script no further than HTTPS does; the vendor's script
//! checks what it downloads itself.
//!
//! The installer runs as the person, in their login home, with a fixed short environment instead
//! of the app's own, and a time bound. Both processes start through [`crate::programs`] with their
//! responsibility disclaimed, so the vendor's script and everything it starts are judged as
//! themselves, never as `Overcoil.app`, and Overcoil's Full Disk Access reaches none of it. Its
//! output never leaves this module: each line it prints only moves the phase on, and a failure is
//! reported as an [`InstallFailure`] the core words.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::{AgentHost, InstallFailure, InstallOutcome, InstallPhase};
use crate::hosts::{self, HostFiles};
use crate::programs::{self, Errors, Input, Program, Started, Starter};

/// The system's own downloader, which every macOS has.
pub const CURL: &str = "/usr/bin/curl";

/// How long an installer may run before it is stopped.
pub const TIME_BOUND: Duration = Duration::from_secs(600);

/// How long downloading the installer script may take.
pub const DOWNLOAD_BOUND: Duration = Duration::from_secs(120);

/// The largest installer script read; the vendors' scripts are tens of kilobytes.
const MAX_SCRIPT_BYTES: u64 = 4 * 1024 * 1024;

/// The `PATH` the downloader and the installer run with: the system's own folders.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The app's own variables the installer may read, when the app has them: who the person is,
/// their shell, which the Codex installer reads to pick the profile its `PATH` line goes in,
/// their temporary folder and their language.
const PASSED_THROUGH: [&str; 5] = ["USER", "LOGNAME", "SHELL", "TMPDIR", "LANG"];

/// A vendor's official installer: the script's address, the shell its documentation pipes it
/// to, and the variables that keep it from asking anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Official {
    pub url: &'static str,
    pub shell: &'static str,
    pub env: &'static [(&'static str, &'static str)],
}

/// The host's official installer, as its vendor documents it for macOS: Claude Code's native
/// installer (`https://code.claude.com/docs/en/setup`) and the Codex CLI's standalone installer
/// (`https://github.com/openai/codex`), told not to ask whether to start Codex or remove another
/// install of it.
pub fn official(host: AgentHost) -> Official {
    match host {
        AgentHost::ClaudeCode => Official {
            url: "https://claude.ai/install.sh",
            shell: "/bin/bash",
            env: &[],
        },
        AgentHost::Codex => Official {
            url: "https://chatgpt.com/codex/install.sh",
            shell: "/bin/sh",
            env: &[("CODEX_NON_INTERACTIVE", "1")],
        },
    }
}

/// Runs a host's installer, reporting each phase as it comes. Tests fake it.
pub trait AgentInstaller {
    /// Installs `host` for the person whose login home is `home`.
    fn install(
        &self,
        host: AgentHost,
        home: &Path,
        progress: &mut dyn FnMut(InstallPhase),
    ) -> Result<(), InstallFailure>;
}

/// Runs the installer, then looks for the host again: found, it is installed; not found, the
/// installer's success is a failure the card says.
pub fn install_and_detect(
    installer: &dyn AgentInstaller,
    files: &dyn HostFiles,
    home: &Path,
    host: AgentHost,
    progress: &mut dyn FnMut(InstallPhase),
) -> InstallOutcome {
    if let Err(failure) = installer.install(host, home, progress) {
        return InstallOutcome::Failed { failure };
    }
    progress(InstallPhase::Checking);
    if hosts::detect(files, home, host) {
        InstallOutcome::Installed
    } else {
        InstallOutcome::Failed {
            failure: InstallFailure::NotFound,
        }
    }
}

/// The installer as processes: the downloader fetches the script, the shell runs it.
#[derive(Clone)]
pub struct ProcessInstaller {
    /// The downloader, `curl` or a stand-in that takes its arguments.
    pub curl: PathBuf,
    /// Where each host's script comes from and what runs it.
    pub official: fn(AgentHost) -> Official,
    /// How long the download may run.
    pub download_bound: Duration,
    /// How long the installer may run.
    pub install_bound: Duration,
    /// The app's own values of [`PASSED_THROUGH`] variables.
    pub passed: Vec<(String, String)>,
    /// What starts the downloader and the installer.
    pub starter: Arc<dyn Starter>,
}

impl std::fmt::Debug for ProcessInstaller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProcessInstaller")
            .field("curl", &self.curl)
            .field("download_bound", &self.download_bound)
            .field("install_bound", &self.install_bound)
            .field("passed", &self.passed)
            .finish_non_exhaustive()
    }
}

/// The downloader's arguments for `url`: no configuration file read, a failure on an HTTP error,
/// redirects followed over HTTPS only, and at most [`MAX_SCRIPT_BYTES`].
pub fn download_arguments(url: &str) -> Vec<String> {
    [
        // First, or curl reads `~/.curlrc`, which could turn off the HTTPS checks below.
        "--disable",
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--max-filesize",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([MAX_SCRIPT_BYTES.to_string(), url.to_owned()])
    .collect()
}

impl ProcessInstaller {
    /// The real installer: the system's `curl`, the vendors' scripts, the bounds and the
    /// variables this process has of those passed through.
    pub fn system() -> Self {
        Self {
            curl: PathBuf::from(CURL),
            official,
            download_bound: DOWNLOAD_BOUND,
            install_bound: TIME_BOUND,
            passed: PASSED_THROUGH
                .iter()
                .filter_map(|name| {
                    std::env::var(name)
                        .ok()
                        .map(|value| ((*name).to_owned(), value))
                })
                .collect(),
            starter: programs::Disclaimed::shared(),
        }
    }

    /// The downloader fetching `url` for the person whose login home is `home`.
    pub fn download_program(&self, url: &str, home: &Path) -> Program {
        Program {
            executable: self.curl.clone(),
            args: download_arguments(url),
            cwd: home.to_path_buf(),
            env: self.environment(home, &[]),
            input: Input::Null,
            errors: Errors::Discarded,
        }
    }

    /// The vendor's shell, reading the script on its standard input, with its output on pipes.
    pub fn install_program(&self, official: &Official, home: &Path) -> Program {
        Program {
            executable: PathBuf::from(official.shell),
            args: Vec::new(),
            cwd: home.to_path_buf(),
            env: self.environment(home, official.env),
            input: Input::Piped,
            errors: Errors::Piped,
        }
    }

    /// `HOME`, the system's `PATH`, the variables passed through and then `extra`, a later one
    /// replacing an earlier one of the same name.
    fn environment(&self, home: &Path, extra: &[(&str, &str)]) -> BTreeMap<String, String> {
        let mut env = BTreeMap::from([
            ("HOME".to_owned(), home.to_string_lossy().into_owned()),
            ("PATH".to_owned(), SYSTEM_PATH.to_owned()),
        ]);
        env.extend(self.passed.iter().cloned());
        env.extend(
            extra
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned())),
        );
        env
    }

    /// The script, fetched into memory over HTTPS only.
    fn download(&self, url: &str, home: &Path) -> Result<Vec<u8>, InstallFailure> {
        let mut child = self
            .starter
            .start(&self.download_program(url, home))
            .map_err(|_| InstallFailure::NotStarted)?;
        let Some(stdout) = child.stdout.take() else {
            child.kill();
            let _ = child.wait();
            return Err(InstallFailure::NotStarted);
        };
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut script = Vec::new();
            let read = stdout.take(MAX_SCRIPT_BYTES).read_to_end(&mut script);
            let _ = sender.send(read.map(|_| script));
        });
        let status = wait_within(&mut child, self.download_bound, &mut || {})?;
        if !status.success() {
            return Err(InstallFailure::Download {
                status: exit_status(status),
            });
        }
        match receiver.recv() {
            Ok(Ok(script)) if !script.is_empty() => Ok(script),
            _ => Err(InstallFailure::Download { status: 0 }),
        }
    }
}

impl AgentInstaller for ProcessInstaller {
    fn install(
        &self,
        host: AgentHost,
        home: &Path,
        progress: &mut dyn FnMut(InstallPhase),
    ) -> Result<(), InstallFailure> {
        let official = (self.official)(host);
        progress(InstallPhase::Downloading);
        let script = self.download(official.url, home)?;
        let mut lines = 0u32;
        progress(InstallPhase::Installing { lines });
        let mut child = self
            .starter
            .start(&self.install_program(&official, home))
            .map_err(|_| InstallFailure::NotStarted)?;
        // The script goes in on its own thread, as a pipe would feed it, so a script that prints
        // a lot before reading on never waits on this one.
        if let Some(mut stdin) = child.stdin.take() {
            thread::spawn(move || {
                let _ = stdin.write_all(&script);
            });
        }
        let (sender, receiver) = mpsc::channel::<()>();
        for stream in [
            child
                .stdout
                .take()
                .map(|out| Box::new(out) as Box<dyn Read + Send>),
            child
                .stderr
                .take()
                .map(|err| Box::new(err) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let sender = sender.clone();
            thread::spawn(move || {
                for _ in BufReader::new(stream).split(b'\n') {
                    if sender.send(()).is_err() {
                        break;
                    }
                }
            });
        }
        drop(sender);
        let status = wait_within(&mut child, self.install_bound, &mut || {
            let mut heard = false;
            while receiver.try_recv().is_ok() {
                lines = lines.saturating_add(1);
                heard = true;
            }
            if heard {
                progress(InstallPhase::Installing { lines });
            }
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(InstallFailure::Installer {
                status: exit_status(status),
            })
        }
    }
}

/// How often a running process is looked at.
const POLL: Duration = Duration::from_millis(100);

/// Waits for `child` to end, calling `tick` each time it looks, and stops it and its group once
/// `bound` has passed since the wait began.
fn wait_within(
    child: &mut Started,
    bound: Duration,
    tick: &mut dyn FnMut(),
) -> Result<ExitStatus, InstallFailure> {
    let deadline = Instant::now() + bound;
    loop {
        tick();
        match child.try_wait() {
            Ok(Some(status)) => {
                tick();
                return Ok(status);
            }
            Ok(None) => {}
            Err(_) => return Err(InstallFailure::NotStarted),
        }
        if Instant::now() >= deadline {
            child.kill();
            let _ = child.wait();
            return Err(InstallFailure::TimedOut);
        }
        thread::sleep(POLL);
    }
}

/// The exit status as a number: the code, or 128 and the signal that ended it.
fn exit_status(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|signal| 128 + signal))
        .unwrap_or(-1)
}
