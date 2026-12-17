//! Starting a run's process with `posix_spawn`, never `fork`: a fork of the many-threaded runtime
//! runs libSystem's fork handlers in the child, which can kill it before it execs when another
//! thread held a lock they take.
//!
//! [`spawn_in_session`] starts an approved run and the bundled Bash's version probe.
//! [`spawn_disclaimed`] starts a run without approval with its responsibility disclaimed, as
//! `spec/decisions/0025-start-runs-without-approval-disclaimed-from-outside-the-bundle.md` records
//! it: `posix_spawn` with `responsibility_spawnattrs_setdisclaim`, so macOS's privacy checks judge
//! the started process as its own responsible process and the helper's Full Disk Access doesn't
//! reach it or anything it starts. [`spawn_disclaimed_with`] starts the same way, with the
//! standard streams the caller chooses, the programs the app and the runtime start for themselves
//! that run code the person's own files choose: a doctor probe, Fix with's login shell and version
//! probe, `open`, and Connect's downloader and installer
//! (`spec/decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md`).
//!
//! The disclaim call has no header. It is looked up with `dlsym` once, so a release without it is
//! a value ([`disclaim_available`]) and the runtime refuses such runs instead of starting them
//! under its own grant. Every spawn sets up what every run gets (`spec/environment/baseline.md`): a
//! new session, standard input on the null device, standard output on a pipe, standard error on a
//! pipe or, for a probe, the null device, no other descriptor, `SIGPIPE` at its default and no
//! signal blocked. Only [`spawn_disclaimed_with`] may put standard input on a pipe instead, for the
//! installer script a shell reads there.

use std::collections::BTreeMap;
use std::ffi::{CString, c_void};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::OnceLock;

/// `POSIX_SPAWN_SETSID` from `<spawn.h>`, which the `libc` crate doesn't define for Apple
/// platforms: the child starts a new session, which also makes it the leader of a new group.
const POSIX_SPAWN_SETSID: libc::c_short = 0x0400;

type SetDisclaim = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, bool) -> libc::c_int;
type ResponsibleFor = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;

#[expect(
    unsafe_code,
    reason = "posix_spawn_file_actions_addchdir_np has no binding in the libc version the workspace locks"
)]
unsafe extern "C" {
    fn posix_spawn_file_actions_addchdir_np(
        actions: *mut libc::posix_spawn_file_actions_t,
        path: *const libc::c_char,
    ) -> libc::c_int;
}

/// A symbol of the running process's images, by name, or none.
#[expect(
    unsafe_code,
    reason = "dlsym is the C library's symbol lookup, and the disclaim call has no header to link against"
)]
fn symbol(name: &std::ffi::CStr) -> Option<*mut c_void> {
    // SAFETY: RTLD_DEFAULT searches every image loaded in the process, and the name is a valid
    // NUL-terminated string that outlives the call; dlsym only reads it.
    let found = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
    (!found.is_null()).then_some(found)
}

/// The disclaim call, looked up once.
#[expect(
    unsafe_code,
    reason = "a symbol found by dlsym becomes callable only through a transmute to its function type"
)]
fn set_disclaim() -> Option<SetDisclaim> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    let address = (*FOUND.get_or_init(|| {
        symbol(c"responsibility_spawnattrs_setdisclaim").map(|found| found as usize)
    }))?;
    // SAFETY: the address is libquarantine's `responsibility_spawnattrs_setdisclaim`, whose
    // signature is `int (posix_spawnattr_t *, bool)`, which `SetDisclaim` spells; a function's
    // address is never null and stays valid for the process's life.
    Some(unsafe { std::mem::transmute::<usize, SetDisclaim>(address) })
}

/// The call that names a process's responsible process, looked up once.
#[expect(
    unsafe_code,
    reason = "a symbol found by dlsym becomes callable only through a transmute to its function type"
)]
fn responsible_for() -> Option<ResponsibleFor> {
    static FOUND: OnceLock<Option<usize>> = OnceLock::new();
    let address = (*FOUND.get_or_init(|| {
        symbol(c"responsibility_get_pid_responsible_for_pid").map(|found| found as usize)
    }))?;
    // SAFETY: the address is `responsibility_get_pid_responsible_for_pid`, whose signature is
    // `pid_t (pid_t)`, which `ResponsibleFor` spells; it stays valid for the process's life.
    Some(unsafe { std::mem::transmute::<usize, ResponsibleFor>(address) })
}

/// Whether this macOS release has the disclaim call. Without it nothing can be started disclaimed.
pub fn disclaim_available() -> bool {
    set_disclaim().is_some()
}

/// The process macOS holds responsible for `pid`, or none when the call is missing or the process
/// is gone. A process started by [`spawn_disclaimed`] is its own, and so is everything below it.
#[expect(
    unsafe_code,
    reason = "the responsible-process call is reached through the function pointer dlsym found"
)]
pub fn responsible_pid(pid: u32) -> Option<u32> {
    let call = responsible_for()?;
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: the call takes a process ID by value and reads no memory the caller owns.
    let responsible = unsafe { call(pid) };
    u32::try_from(responsible).ok().filter(|found| *found > 0)
}

/// A process [`spawn_in_session`], [`spawn_disclaimed`] or [`spawn_disclaimed_with`] started: its
/// ID, which is also its session and group ID, the write end of its standard input, none when
/// that is the null device, and the read ends of its standard output and of its standard error,
/// none when that went to the null device.
#[derive(Debug)]
pub struct Started {
    pub pid: u32,
    pub stdin: Option<OwnedFd>,
    pub stdout: OwnedFd,
    pub stderr: Option<OwnedFd>,
}

/// Where a started process's standard input comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    /// The null device, which reads end of file at once.
    Null,
    /// A pipe whose write end [`Started`] holds.
    Piped,
}

/// Where a started process's standard error goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Errors {
    /// A pipe whose read end [`Started`] holds.
    Piped,
    /// The null device, for a process whose standard error nothing reads.
    Discarded,
}

fn text(value: &[u8]) -> io::Result<CString> {
    CString::new(value).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a NUL byte can\u{2019}t reach a process",
        )
    })
}

/// A pipe whose two ends sit above the standard descriptors and close on exec, so neither a
/// later child of the runtime nor this one inherits them unless the spawn hands them over.
#[expect(
    unsafe_code,
    reason = "pipe and fcntl are C library calls, and the standard library has no pipe"
)]
fn pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut ends = [0 as libc::c_int; 2];
    // SAFETY: the array has room for the two descriptors pipe writes.
    if unsafe { libc::pipe(ends.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: pipe succeeded, so both descriptors are open and owned by nothing else.
    let (read, write) = unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
    let lift = |fd: OwnedFd| -> io::Result<OwnedFd> {
        // SAFETY: the descriptor is open; F_DUPFD_CLOEXEC returns a new descriptor numbered 3 or
        // above with close-on-exec set, or -1.
        let lifted = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 3) };
        if lifted < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fcntl succeeded, so the new descriptor is open and owned by nothing else; the
        // original closes when `fd` drops.
        Ok(unsafe { OwnedFd::from_raw_fd(lifted) })
    };
    Ok((lift(read)?, lift(write)?))
}

fn check(status: libc::c_int) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status))
    }
}

/// The spawn's attributes and file actions, destroyed when dropped.
struct Setup {
    attrs: libc::posix_spawnattr_t,
    actions: libc::posix_spawn_file_actions_t,
}

impl Drop for Setup {
    #[expect(
        unsafe_code,
        reason = "the spawn attributes and file actions are freed through the C library"
    )]
    fn drop(&mut self) {
        // SAFETY: both were initialized by `Setup::new` before it returned, and are destroyed
        // once, here.
        unsafe {
            libc::posix_spawnattr_destroy(&raw mut self.attrs);
            libc::posix_spawn_file_actions_destroy(&raw mut self.actions);
        }
    }
}

impl Setup {
    #[expect(
        unsafe_code,
        reason = "posix_spawn's attributes and file actions are set up through the C library"
    )]
    fn new(
        disclaim: Option<SetDisclaim>,
        cwd: &CString,
        stdin: Option<&OwnedFd>,
        stdout: &OwnedFd,
        stderr: Option<&OwnedFd>,
    ) -> io::Result<Self> {
        let mut setup = Self {
            attrs: std::ptr::null_mut(),
            actions: std::ptr::null_mut(),
        };
        // SAFETY: init writes an attributes object into the field it is handed; on failure the
        // field stays null, which destroy ignores.
        check(unsafe { libc::posix_spawnattr_init(&raw mut setup.attrs) })?;
        // SAFETY: as for the attributes.
        check(unsafe { libc::posix_spawn_file_actions_init(&raw mut setup.actions) })?;
        let flags = POSIX_SPAWN_SETSID
            | libc::POSIX_SPAWN_CLOEXEC_DEFAULT as libc::c_short
            | libc::POSIX_SPAWN_SETSIGDEF as libc::c_short
            | libc::POSIX_SPAWN_SETSIGMASK as libc::c_short;
        // SAFETY: the attributes object was initialized above; the flags are the platform's.
        check(unsafe { libc::posix_spawnattr_setflags(&raw mut setup.attrs, flags) })?;
        // SAFETY: zeroed is a valid sigset_t, and sigemptyset and sigaddset write only the set
        // they are handed, which lives for the calls.
        let mut defaults: libc::sigset_t = unsafe { std::mem::zeroed() };
        // SAFETY: as above.
        let mut mask: libc::sigset_t = unsafe { std::mem::zeroed() };
        // SAFETY: both sets are owned here and outlive the calls; setsigdefault and setsigmask
        // copy them into the initialized attributes.
        unsafe {
            libc::sigemptyset(&raw mut defaults);
            libc::sigaddset(&raw mut defaults, libc::SIGPIPE);
            libc::sigemptyset(&raw mut mask);
            check(libc::posix_spawnattr_setsigdefault(
                &raw mut setup.attrs,
                &raw const defaults,
            ))?;
            check(libc::posix_spawnattr_setsigmask(
                &raw mut setup.attrs,
                &raw const mask,
            ))?;
        }
        if let Some(disclaim) = disclaim {
            // SAFETY: the attributes object was initialized above, and the function pointer is
            // the disclaim call `set_disclaim` found, which only writes into that object.
            check(unsafe { disclaim(&raw mut setup.attrs, true) })?;
        }
        // SAFETY: the file actions object was initialized above; each path is NUL-terminated and
        // copied by the call; the descriptors are open in this process until the spawn returns.
        unsafe {
            match stdin {
                Some(stdin) => check(libc::posix_spawn_file_actions_adddup2(
                    &raw mut setup.actions,
                    stdin.as_raw_fd(),
                    0,
                ))?,
                None => check(libc::posix_spawn_file_actions_addopen(
                    &raw mut setup.actions,
                    0,
                    c"/dev/null".as_ptr(),
                    libc::O_RDONLY,
                    0,
                ))?,
            }
            check(libc::posix_spawn_file_actions_adddup2(
                &raw mut setup.actions,
                stdout.as_raw_fd(),
                1,
            ))?;
            match stderr {
                Some(stderr) => check(libc::posix_spawn_file_actions_adddup2(
                    &raw mut setup.actions,
                    stderr.as_raw_fd(),
                    2,
                ))?,
                None => check(libc::posix_spawn_file_actions_addopen(
                    &raw mut setup.actions,
                    2,
                    c"/dev/null".as_ptr(),
                    libc::O_WRONLY,
                    0,
                ))?,
            }
            check(posix_spawn_file_actions_addchdir_np(
                &raw mut setup.actions,
                cwd.as_ptr(),
            ))?;
        }
        Ok(setup)
    }
}

/// Starts `executable` with `args` in `cwd` with exactly `env`, as the leader of a new session,
/// under the caller's own responsibility, with standard error where `errors` says.
pub fn spawn_in_session(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    errors: Errors,
) -> io::Result<Started> {
    spawn(executable, args, cwd, env, None, Input::Null, errors)
}

/// Starts `executable` with `args` in `cwd` with exactly `env`, its responsibility disclaimed,
/// as the leader of a new session, with standard error on a pipe. Fails, starting nothing, when
/// the disclaim call is missing or refuses, so a run is never started under the caller's own
/// responsibility in its place.
pub fn spawn_disclaimed(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
) -> io::Result<Started> {
    spawn_disclaimed_with(executable, args, cwd, env, Input::Null, Errors::Piped)
}

/// Starts `executable` as [`spawn_disclaimed`] does, with standard input where `input` says and
/// standard error where `errors` says. Fails, starting nothing, when the disclaim call is missing
/// or refuses, so the program is never started under the caller's own responsibility in its
/// place.
pub fn spawn_disclaimed_with(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    input: Input,
    errors: Errors,
) -> io::Result<Started> {
    let disclaim = set_disclaim().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "this macOS release can\u{2019}t start a process with its responsibility disclaimed",
        )
    })?;
    spawn(executable, args, cwd, env, Some(disclaim), input, errors)
}

/// The spawn every start goes through: `disclaim`, when given, is set on the attributes.
#[expect(
    unsafe_code,
    reason = "posix_spawn is the only call that starts a new session without a fork and carries the disclaim attribute; the standard library's spawn can do neither"
)]
fn spawn(
    executable: &Path,
    args: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    disclaim: Option<SetDisclaim>,
    input: Input,
    errors: Errors,
) -> io::Result<Started> {
    let program = text(executable.as_os_str().as_bytes())?;
    let cwd = text(cwd.as_os_str().as_bytes())?;
    let mut argv = vec![program.clone()];
    for arg in args {
        argv.push(text(arg.as_bytes())?);
    }
    let envp = env
        .iter()
        .map(|(name, value)| text(format!("{name}={value}").as_bytes()))
        .collect::<io::Result<Vec<_>>>()?;
    let mut argv_ptrs: Vec<*mut libc::c_char> =
        argv.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    argv_ptrs.push(std::ptr::null_mut());
    let mut envp_ptrs: Vec<*mut libc::c_char> =
        envp.iter().map(|var| var.as_ptr().cast_mut()).collect();
    envp_ptrs.push(std::ptr::null_mut());
    let (stdin, stdin_child) = match input {
        Input::Piped => {
            let (read, write) = pipe()?;
            (Some(write), Some(read))
        }
        Input::Null => (None, None),
    };
    let (stdout, stdout_child) = pipe()?;
    let (stderr, stderr_child) = match errors {
        Errors::Piped => {
            let (read, write) = pipe()?;
            (Some(read), Some(write))
        }
        Errors::Discarded => (None, None),
    };
    let setup = Setup::new(
        disclaim,
        &cwd,
        stdin_child.as_ref(),
        &stdout_child,
        stderr_child.as_ref(),
    )?;
    let mut pid: libc::pid_t = 0;
    // SAFETY: the attributes and file actions were initialized by `Setup::new`; the program,
    // argument and environment strings live in vectors owned here until after the call, each
    // pointer array ends with a null pointer, and posix_spawn writes only the process ID.
    let status = unsafe {
        libc::posix_spawn(
            &raw mut pid,
            program.as_ptr(),
            &raw const setup.actions,
            &raw const setup.attrs,
            argv_ptrs.as_ptr(),
            envp_ptrs.as_ptr(),
        )
    };
    drop(setup);
    // The child holds its own copies; the caller keeps only its own ends.
    drop(stdin_child);
    drop(stdout_child);
    drop(stderr_child);
    check(status)?;
    let pid = u32::try_from(pid)
        .map_err(|_| io::Error::other("posix_spawn reported a negative process ID"))?;
    Ok(Started {
        pid,
        stdin,
        stdout,
        stderr,
    })
}

/// Waits for the process `pid` to end and answers its wait status as `waitpid` reports it. It
/// blocks, so a caller in an asynchronous context runs it on a blocking thread.
#[expect(
    unsafe_code,
    reason = "waitpid is the C library's call for reaping a child the standard library didn't start"
)]
pub fn wait(pid: u32) -> io::Result<i32> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a process ID"))?;
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: waitpid writes the status into the integer it is handed, which lives for the
        // call; the process is a child of this one.
        let reaped = unsafe { libc::waitpid(pid, &raw mut status, 0) };
        if reaped == pid {
            return Ok(status);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// The wait status of the process `pid` when it has ended, reaping it, or none while it runs.
#[expect(
    unsafe_code,
    reason = "waitpid is the C library's call for reaping a child the standard library didn't start"
)]
pub fn try_wait(pid: u32) -> io::Result<Option<i32>> {
    let pid = libc::pid_t::try_from(pid)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "not a process ID"))?;
    let mut status: libc::c_int = 0;
    loop {
        // SAFETY: waitpid writes the status into the integer it is handed, which lives for the
        // call; the process is a child of this one, and WNOHANG returns at once.
        let reaped = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
        if reaped == pid {
            return Ok(Some(status));
        }
        if reaped == 0 {
            return Ok(None);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Ends every process in the group `group` with `SIGKILL`. The group is a started process's,
/// which leads it; group 0 would be the caller's own and group 1 launchd's, so neither is ever
/// signalled.
#[expect(
    unsafe_code,
    reason = "killpg is the C library's call for signalling a process group"
)]
pub fn kill_group(group: u32) -> io::Result<()> {
    let group = libc::pid_t::try_from(group)
        .ok()
        .filter(|group| *group > 1)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not a started group"))?;
    // SAFETY: killpg takes a group ID and a signal by value and reads no memory.
    if unsafe { libc::killpg(group, libc::SIGKILL) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    /// The platform's spawn starting real processes, which `make test-macos` runs. Nothing here
    /// reads a protected location, so the privacy checks are never reached.
    #[cfg(target_os = "macos")]
    mod macos {
        use super::super::*;
        use std::io::Read;

        #[expect(
            unsafe_code,
            reason = "kill with signal 0 is the C library's existence check"
        )]
        fn alive(pid: libc::pid_t) -> bool {
            // SAFETY: kill with signal 0 sends nothing and reads no memory; it only asks whether
            // the process exists.
            unsafe { libc::kill(pid, 0) == 0 }
        }

        fn read_all(fd: OwnedFd) -> String {
            let mut text = String::new();
            std::fs::File::from(fd).read_to_string(&mut text).unwrap();
            text
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn this_release_has_the_disclaim_call() {
            assert!(disclaim_available());
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_disclaimed_process_is_its_own_responsible_process_and_leads_its_group() {
            let env = BTreeMap::from([("ONLY".to_owned(), "this".to_owned())]);
            let started = spawn_disclaimed(
                Path::new("/bin/sh"),
                &[
                    "-c".to_owned(),
                    "printf '%s %s %s\\n' \"$ONLY\" \"$(pwd)\" \"$(ps -o pgid= -p $$ | tr -d ' ')\"; read -r line; printf 'stdin:%s' \"$line\" >&2; sleep 1"
                        .to_owned(),
                ],
                Path::new("/"),
                &env,
            )
            .unwrap();
            assert_eq!(responsible_pid(started.pid), Some(started.pid));
            let pid = started.pid;
            let stdout = read_all(started.stdout);
            let stderr = read_all(started.stderr.unwrap());
            let status = wait(pid).unwrap();
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 0);
            let words: Vec<&str> = stdout.split_whitespace().collect();
            assert_eq!(words[..2], ["this", "/"]);
            assert_eq!(words[2], pid.to_string(), "the process leads its own group");
            assert_eq!(stderr, "stdin:", "standard input is the null device");
        }

        /// What a process started in a session of its own reports on standard output: its
        /// environment, working directory, group, state, terminal and standard input. On
        /// standard error, `lsof` lists the descriptors the shell holds; it is started with no
        /// pipe of its own, so the shell holds only what the spawn gave it.
        const REPORT: &str = "printf '%s %s %s ' \"$ONLY\" \"$(pwd)\" \"$(ps -o pgid=,stat=,tty= -p $$ | awk '{print $1 \",\" $2 \",\" $3}')\"; if read -r line; then echo \"stdin:$line\"; else echo stdin:eof; fi; /usr/sbin/lsof -a -p $$ -d 0-1023 -F f >&2; sleep 1";

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_process_in_a_session_of_its_own_leads_it_under_the_callers_responsibility() {
            let env = BTreeMap::from([("ONLY".to_owned(), "this".to_owned())]);
            let started = spawn_in_session(
                Path::new("/bin/sh"),
                &["-c".to_owned(), REPORT.to_owned()],
                Path::new("/"),
                &env,
                Errors::Piped,
            )
            .unwrap();
            let pid = started.pid;
            assert_ne!(
                responsible_pid(pid),
                Some(pid),
                "nothing is disclaimed: the process isn\u{2019}t its own responsible process"
            );
            let stdout = read_all(started.stdout);
            let stderr = read_all(started.stderr.unwrap());
            let status = wait(pid).unwrap();
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 0);
            let words: Vec<&str> = stdout.split_whitespace().collect();
            assert_eq!(words[..2], ["this", "/"], "{stdout}");
            let [group, state, terminal] = words[2].split(',').collect::<Vec<_>>()[..] else {
                panic!("{stdout}");
            };
            assert_eq!(group, pid.to_string(), "the process leads its own group");
            assert!(
                state.contains('s'),
                "the process leads its own session: {state}"
            );
            assert_eq!(terminal, "??", "the process has no controlling terminal");
            assert_eq!(words[3], "stdin:eof", "standard input is the null device");
            let held: Vec<&str> = stderr
                .lines()
                .filter_map(|line| line.strip_prefix('f'))
                .collect();
            assert_eq!(
                held,
                ["0", "1", "2"],
                "no descriptor beyond the standard three"
            );
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_discarded_standard_error_goes_to_the_null_device() {
            let started = spawn_in_session(
                Path::new("/bin/sh"),
                &[
                    "-c".to_owned(),
                    "printf 'lost' >&2 && [ \"$(stat -f %HT%Hr -L /dev/fd/2)\" = \"$(stat -f %HT%Hr /dev/null)\" ] && printf kept"
                        .to_owned(),
                ],
                Path::new("/"),
                &BTreeMap::new(),
                Errors::Discarded,
            )
            .unwrap();
            assert!(started.stderr.is_none());
            let pid = started.pid;
            let stdout = read_all(started.stdout);
            let status = wait(pid).unwrap();
            assert_eq!(libc::WEXITSTATUS(status), 0);
            assert_eq!(stdout, "kept");
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_disclaimed_process_reads_its_input_from_a_pipe_and_can_discard_its_errors() {
            use std::io::Write;
            let started = spawn_disclaimed_with(
                Path::new("/bin/sh"),
                &[
                    "-c".to_owned(),
                    "printf 'lost' >&2; read -r line; printf 'read:%s' \"$line\"; read -r more || printf ',eof'"
                        .to_owned(),
                ],
                Path::new("/"),
                &BTreeMap::new(),
                Input::Piped,
                Errors::Discarded,
            )
            .unwrap();
            assert_eq!(responsible_pid(started.pid), Some(started.pid));
            assert!(started.stderr.is_none());
            let pid = started.pid;
            let mut stdin = std::fs::File::from(started.stdin.unwrap());
            stdin.write_all(b"the script\n").unwrap();
            // Closing the write end is the end of the script.
            drop(stdin);
            let stdout = read_all(started.stdout);
            assert_eq!(libc::WEXITSTATUS(wait(pid).unwrap()), 0);
            assert_eq!(stdout, "read:the script,eof");
            // A spawn whose input is the null device hands back no pipe for it.
            let started = spawn_disclaimed(
                Path::new("/usr/bin/true"),
                &[],
                Path::new("/"),
                &BTreeMap::new(),
            )
            .unwrap();
            assert!(started.stdin.is_none());
            wait(started.pid).unwrap();
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_running_process_is_seen_running_and_its_killed_group_is_reaped() {
            // The shell leaves a child in its group, which the kill ends with it.
            let started = spawn_disclaimed_with(
                Path::new("/bin/sh"),
                &["-c".to_owned(), "sleep 30 & echo $!; wait".to_owned()],
                Path::new("/"),
                &BTreeMap::new(),
                Input::Null,
                Errors::Discarded,
            )
            .unwrap();
            let pid = started.pid;
            let mut stdout = std::fs::File::from(started.stdout);
            let mut line = Vec::new();
            let mut byte = [0u8; 1];
            while stdout.read(&mut byte).unwrap() == 1 && byte[0] != b'\n' {
                line.push(byte[0]);
            }
            let child: libc::pid_t = String::from_utf8(line).unwrap().parse().unwrap();
            assert_eq!(try_wait(pid).unwrap(), None, "the shell still runs");
            kill_group(pid).unwrap();
            let status = wait(pid).unwrap();
            assert!(libc::WIFSIGNALED(status));
            assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
            // The child is gone too, once launchd reaps it.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while alive(child) && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            assert!(
                !alive(child),
                "the group's other process was killed with it"
            );
            assert_eq!(
                kill_group(0).unwrap_err().kind(),
                io::ErrorKind::InvalidInput,
                "the caller's own group is never signalled"
            );
            assert_eq!(
                kill_group(1).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_program_that_cant_start_is_an_error() {
            let missing = Path::new("/nonexistent/overcoil-test-program");
            let error =
                spawn_disclaimed(missing, &[], Path::new("/"), &BTreeMap::new()).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            let error = spawn_in_session(
                missing,
                &[],
                Path::new("/"),
                &BTreeMap::new(),
                Errors::Piped,
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_working_directory_that_isnt_one_starts_nothing() {
            let error = spawn_in_session(
                Path::new("/bin/echo"),
                &[],
                Path::new("/nonexistent/overcoil-test-directory"),
                &BTreeMap::new(),
                Errors::Piped,
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }

        #[test]
        #[ignore = "starts real processes with the platform's spawn; make test-macos runs it"]
        fn a_nul_byte_starts_nothing() {
            let error = spawn_disclaimed(
                Path::new("/bin/echo"),
                &["a\0b".to_owned()],
                Path::new("/"),
                &BTreeMap::new(),
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            let error = spawn_in_session(
                Path::new("/bin/echo"),
                &[],
                Path::new("/"),
                &BTreeMap::from([("A".to_owned(), "a\0b".to_owned())]),
                Errors::Discarded,
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
    }
}
