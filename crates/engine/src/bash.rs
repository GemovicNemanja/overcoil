//! The `bash` runner (`ARCHITECTURE.md` §3.6, `spec/environment/bash.md`): the bundled Bash, started as
//! `<bundled bash> --noprofile --norc <script file>` under the composed environment, with the
//! Run block's bytes in a file only the login user can read.
//!
//! Nothing here chooses where the script file lives or builds the environment. The caller writes
//! the script with [`write_script`], builds the environment with [`crate::environment::build`],
//! and starts [`invocation`]'s result with [`crate::process::run`], so a `bash` run gets exactly
//! the capture and outcome handling an `argv` run gets. The protected names are absent because
//! the environment is built from nothing and checked against the registry before the spawn.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use crate::process::{self, Bounded, BoundedError, Groups, Invocation};

/// The executable's name inside the bundled Bash directory.
pub const EXECUTABLE_NAME: &str = "bash";

/// The only arguments before the script file. `--noprofile` keeps every login file unread and
/// `--norc` every interactive one; `BASH_ENV`, the one startup file a non-interactive Bash still
/// reads, is a protected name and never in the environment.
pub const FLAGS: [&str; 2] = ["--noprofile", "--norc"];

/// The longest version string recorded, which is the repair package's bound for it
/// (`spec/results/repair-package.schema.json`).
pub const MAX_VERSION_BYTES: usize = 64;

/// How long the version probe may take before the Bash is treated as broken.
pub const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// Why the bundled Bash couldn't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BashError {
    /// No bundled Bash directory is configured.
    NotConfigured,
    /// The bundled Bash directory holds no executable file named `bash`.
    NotExecutable { path: PathBuf },
    /// A path the invocation needs isn't UTF-8, so it can't be a process string.
    PathNotUtf8 { path: PathBuf },
    /// The version probe didn't report a usable version.
    Version { reason: String },
}

impl std::fmt::Display for BashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotConfigured => f.write_str("no bundled Bash directory is configured"),
            Self::NotExecutable { path } => {
                write!(f, "{} isn\u{2019}t an executable file", path.display())
            }
            Self::PathNotUtf8 { path } => {
                write!(f, "the path {} isn\u{2019}t UTF-8", path.display())
            }
            Self::Version { reason } => {
                write!(
                    f,
                    "the bundled Bash didn\u{2019}t report its version: {reason}"
                )
            }
        }
    }
}

impl std::error::Error for BashError {}

/// The bundled Bash executable in `bash_dir`, when it is an executable regular file. Nothing is
/// searched: the directory is the one Overcoil ships, so `PATH` plays no part.
pub fn executable(bash_dir: Option<&Path>) -> Result<PathBuf, BashError> {
    let dir = bash_dir.ok_or(BashError::NotConfigured)?;
    let path = dir.join(EXECUTABLE_NAME);
    let usable = fs::metadata(&path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
    if usable {
        Ok(path)
    } else {
        Err(BashError::NotExecutable { path })
    }
}

/// The arguments after the executable: the two flags and the script file, and nothing else, so
/// `$#` is 0 and `$0` names the script file.
pub fn arguments(script: &Path) -> Result<Vec<String>, BashError> {
    let script = script.to_str().ok_or_else(|| BashError::PathNotUtf8 {
        path: script.to_path_buf(),
    })?;
    let mut args: Vec<String> = FLAGS.iter().map(|flag| (*flag).to_owned()).collect();
    args.push(script.to_owned());
    Ok(args)
}

/// The invocation [`crate::process::run`] starts for a `bash` block.
pub fn invocation(
    bash: &Path,
    script: &Path,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
) -> Result<Invocation, BashError> {
    Ok(Invocation {
        executable: bash.to_path_buf(),
        args: arguments(script)?,
        cwd,
        env,
    })
}

/// Writes the Run block's bytes, unchanged, to a new file only the login user can read. The file
/// must not exist yet, and a symbolic link at the path is refused rather than followed.
pub fn write_script(path: &Path, source: &str) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(source.as_bytes())?;
    file.sync_all()
}

/// Asks the bundled Bash for its version, as the running shell reports it in `BASH_VERSION`, so
/// the value recorded for a run is the one its script would see. The probe starts Bash with the
/// same flags, an empty environment, no standard input and `/` as its working directory, in a
/// process group of its own that nothing outlives, and reads nothing but the value it prints.
pub async fn version(bash: &Path, groups: Arc<dyn Groups>) -> Result<String, BashError> {
    version_within(bash, groups, VERSION_TIMEOUT).await
}

async fn version_within(
    bash: &Path,
    groups: Arc<dyn Groups>,
    timeout: Duration,
) -> Result<String, BashError> {
    let invocation = Invocation {
        executable: bash.to_path_buf(),
        args: FLAGS
            .into_iter()
            .chain(["-c", "printf '%s' \"$BASH_VERSION\""])
            .map(str::to_owned)
            .collect(),
        cwd: PathBuf::from("/"),
        env: BTreeMap::new(),
    };
    let failed = |reason: String| BashError::Version { reason };
    let Bounded { status, stdout } =
        process::run_bounded(&invocation, groups, timeout, MAX_VERSION_BYTES)
            .await
            .map_err(|error| match error {
                BoundedError::Spawn(reason) | BoundedError::Io(reason) => failed(reason),
                BoundedError::TimedOut => failed(format!("no answer within {timeout:?}")),
            })?;
    if !status.success() {
        return Err(failed(format!("the probe ended with {status}")));
    }
    parse_version(&stdout).map_err(failed)
}

/// A version is 1 to 64 bytes of printable ASCII: what `BASH_VERSION` holds, such as
/// `5.3.20(1)-release`, and nothing a surface would have to escape.
fn parse_version(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("it printed nothing".to_owned());
    }
    if bytes.len() > MAX_VERSION_BYTES {
        return Err(format!("it printed more than {MAX_VERSION_BYTES} bytes"));
    }
    if !bytes.iter().all(|byte| byte.is_ascii_graphic()) {
        return Err("it printed something other than printable ASCII".to_owned());
    }
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::testing::{ShellGroups, held_until, kill, written_pid};
    use overcoil_fixtures::executable;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-bash-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_invocation_is_the_two_flags_and_the_script_file() {
        let args = arguments(Path::new("/private/run/script.bash")).unwrap();
        assert_eq!(args, ["--noprofile", "--norc", "/private/run/script.bash"]);
        let invocation = invocation(
            Path::new("/opt/overcoil/bash/bash"),
            Path::new("/s"),
            PathBuf::from("/"),
            BTreeMap::new(),
        )
        .unwrap();
        assert_eq!(invocation.executable, Path::new("/opt/overcoil/bash/bash"));
        assert_eq!(invocation.args.len(), 3);
    }

    #[test]
    fn the_executable_must_be_an_executable_file_in_the_directory() {
        let dir = scratch("exe");
        assert_eq!(executable(None), Err(BashError::NotConfigured));
        assert_eq!(
            executable(Some(&dir)),
            Err(BashError::NotExecutable {
                path: dir.join("bash")
            })
        );
        fs::write(dir.join("bash"), "").unwrap();
        fs::set_permissions(dir.join("bash"), fs::Permissions::from_mode(0o600)).unwrap();
        assert!(executable(Some(&dir)).is_err(), "not executable");
        fs::set_permissions(dir.join("bash"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(executable(Some(&dir)), Ok(dir.join("bash")));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_script_is_written_once_unchanged_and_private() {
        let dir = scratch("script");
        let path = dir.join("script.bash");
        let source = "printf '%s\\n' \"$OC_WORD\"\n# no trailing newline change\n";
        write_script(&path, source).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), source);
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            write_script(&path, "other").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        let link = dir.join("link.bash");
        std::os::unix::fs::symlink(dir.join("elsewhere"), &link).unwrap();
        assert!(
            write_script(&link, "x").is_err(),
            "a link is never followed"
        );
        assert!(!dir.join("elsewhere").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_version_is_short_printable_ascii() {
        assert_eq!(
            parse_version(b"5.3.20(1)-release").unwrap(),
            "5.3.20(1)-release"
        );
        assert!(parse_version(b"").is_err());
        assert!(parse_version(b"5.3 20").is_err());
        assert!(parse_version(b"5.3\n").is_err());
        assert!(parse_version(&[b'5'; MAX_VERSION_BYTES]).is_ok());
        assert!(parse_version(&[b'5'; MAX_VERSION_BYTES + 1]).is_err());
    }

    #[tokio::test]
    async fn a_probe_that_fails_is_an_error() {
        let dir = scratch("probe");
        let fake = dir.join("bash");
        executable::write(&fake, "#!/bin/sh\nexit 3\n", 0o700).unwrap();
        assert_eq!(
            version(&fake, Arc::new(ShellGroups)).await,
            Err(BashError::Version {
                reason: "the probe ended with exit status: 3".to_owned()
            })
        );
        executable::write(&fake, "#!/bin/sh\nprintf 'x y'\n", 0o700).unwrap();
        assert_eq!(
            version(&fake, Arc::new(ShellGroups)).await,
            Err(BashError::Version {
                reason: "it printed something other than printable ASCII".to_owned()
            })
        );
        assert!(matches!(
            version(&dir.join("missing"), Arc::new(ShellGroups)).await,
            Err(BashError::Version { .. })
        ));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The bound is held until the fake shell has started its child and written the child's ID,
    /// so the stop always finds the child in the group.
    #[tokio::test(start_paused = true)]
    async fn a_probe_that_hangs_is_stopped_with_its_group() {
        let dir = scratch("hang");
        let fake = dir.join("bash");
        let pid = dir.join("child.pid");
        executable::write(
            &fake,
            &format!(
                "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nwait\n",
                pid.display()
            ),
            0o700,
        )
        .unwrap();
        let probe = version_within(&fake, Arc::new(ShellGroups), Duration::from_millis(300));
        assert_eq!(
            held_until(probe, || written_pid(&pid).is_some()).await,
            Err(BashError::Version {
                reason: "no answer within 300ms".to_owned()
            })
        );
        let child = written_pid(&pid).unwrap();
        assert!(!kill("0", &child), "the probe's child was stopped");
        fs::remove_dir_all(&dir).unwrap();
    }
}
