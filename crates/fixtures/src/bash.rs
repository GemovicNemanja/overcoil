//! Finds a Bash 5 for tests that start one.
//!
//! The one Overcoil bundles is built by `scripts/build-bash.sh` into `target/bash/dist/`, on a Mac,
//! and never by `make check` or CI. A test takes that one when it is there, and otherwise a system
//! Bash whose major version is 5 or later, which a Linux runner has as `/bin/bash`. A Mac with
//! neither has only Bash 3.2, which is not the shell a `bash` block runs under, so the test skips
//! and prints why: a skipped test says so on standard error, and never passes silently.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where the Bash a test uses came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `target/bash/dist/bash`, the pinned build.
    Built,
    /// A system Bash with major version 5 or later.
    System,
}

/// A Bash a test may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub path: PathBuf,
    /// The directory holding it, which stands in for the bundled Bash directory.
    pub dir: PathBuf,
    pub origin: Origin,
    /// `BASH_VERSION`, as the shell reports it.
    pub version: String,
}

/// The executable `scripts/build-bash.sh` produces in this checkout.
pub fn built_bash() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/bash/dist/bash")
}

/// The system Bash paths a test may fall back to, in order.
pub const SYSTEM_BASH: [&str; 2] = ["/bin/bash", "/usr/bin/bash"];

/// A Bash 5 for tests, or the reason there is none.
pub fn locate() -> Result<Located, String> {
    let built = built_bash();
    if built.is_file() {
        let version = version_of(&built)?;
        return Ok(Located {
            dir: parent(&built)?,
            path: built,
            origin: Origin::Built,
            version,
        });
    }
    let mut seen = Vec::new();
    for candidate in SYSTEM_BASH.map(PathBuf::from) {
        if !candidate.is_file() {
            continue;
        }
        let version = version_of(&candidate)?;
        if major(&version) >= Some(5) {
            return Ok(Located {
                dir: parent(&candidate)?,
                path: candidate,
                origin: Origin::System,
                version,
            });
        }
        seen.push(format!("{} is {version}", candidate.display()));
    }
    Err(format!(
        "no Bash 5: {} is not built (run `make bash` on a Mac){}{}",
        built.display(),
        if seen.is_empty() { "" } else { ", and " },
        seen.join(", ")
    ))
}

/// [`locate`], printing the skip and its reason to standard error when there is no Bash 5, so a
/// test that returns early is visibly skipped rather than silently passed.
pub fn locate_or_skip(test: &str) -> Option<Located> {
    match locate() {
        Ok(located) => {
            eprintln!(
                "{test}: running against {} ({:?}, {})",
                located.path.display(),
                located.origin,
                located.version
            );
            Some(located)
        }
        Err(reason) => {
            eprintln!("SKIPPED {test}: {reason}");
            None
        }
    }
}

fn parent(path: &Path) -> Result<PathBuf, String> {
    path.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{} has no directory", path.display()))
}

fn version_of(bash: &Path) -> Result<String, String> {
    let output = Command::new(bash)
        .args([
            "--noprofile",
            "--norc",
            "-c",
            "printf '%s' \"$BASH_VERSION\"",
        ])
        .env_clear()
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{} didn't start: {error}", bash.display()))?;
    if !output.status.success() {
        return Err(format!("{} ended with {}", bash.display(), output.status));
    }
    String::from_utf8(output.stdout).map_err(|_| format!("{} printed non-UTF-8", bash.display()))
}

fn major(version: &str) -> Option<u32> {
    version.split('.').next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn majors_are_read_from_the_version() {
        assert_eq!(major("5.3.20(1)-release"), Some(5));
        assert_eq!(major("3.2.57(1)-release"), Some(3));
        assert_eq!(major("x"), None);
    }

    #[test]
    fn the_built_bash_sits_in_the_build_directory() {
        assert!(built_bash().ends_with("target/bash/dist/bash"));
        match locate() {
            Ok(located) => assert!(major(&located.version) >= Some(5)),
            Err(reason) => assert!(reason.starts_with("no Bash 5")),
        }
    }
}
