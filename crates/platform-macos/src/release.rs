//! The check of a release bundle before it replaces the installed one
//! (`spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md`, point 5): one
//! function, [`verify_release`], that the built-in updater calls for what it staged and the app
//! calls again before it swaps the bundles.
//!
//! It runs `verify_release_bundle` from the `bundle-checks.sh` the caller names, the same
//! function `install.sh` and `update.sh` run, so the rule lives in one place: the team comes from
//! the installed app, every executable of the new bundle verifies strictly and carries the
//! requirement of decision 0047 for that team, the bundle satisfies the installed app's own
//! designated requirement and reports one version throughout, and Gatekeeper must accept it,
//! asked whether or not it carries the download quarantine attribute. The caller passes the
//! installed bundle's own sealed copy of the script, so what judges a download is what the person
//! already trusts, never something the download brought.
//!
//! The script runs under macOS's `/bin/bash` with an environment of its own: `PATH` holds only
//! the system's folders, so the tools it starts (`codesign`, `spctl`, `xattr`, `plutil`) are
//! macOS's own.

use std::path::Path;
use std::process::{Command, Stdio};

/// The folders the check finds its tools in.
pub const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The shell that runs the check, macOS's own.
const BASH: &str = "/bin/bash";

/// The check's program: it defines the `fail` the script expects of its caller, which ends the
/// check with the reason on standard error, sources the script and asks for Gatekeeper's
/// assessment whatever the bundle's attributes.
const PROGRAM: &str = "set -euo pipefail\n\
fail() { printf '%s\\n' \"$*\" >&2; exit 1; }\n\
. \"$1\"\n\
verify_release_bundle \"$2\" \"$3\" assess\n";

/// Whether the bundle `staged` may replace the bundle `installed`, judged by
/// `verify_release_bundle` in the script at `checks`, which should be `installed`'s own sealed
/// copy. `Ok` when it may; otherwise the check's reason, the last line it wrote to standard
/// error, for a log only.
pub fn verify_release(checks: &Path, staged: &Path, installed: &Path) -> Result<(), String> {
    verify_release_on_path(checks, staged, installed, SYSTEM_PATH)
}

/// [`verify_release`] with the tools found on `path`, so a test can put stand-ins first.
pub fn verify_release_on_path(
    checks: &Path,
    staged: &Path,
    installed: &Path,
    path: &str,
) -> Result<(), String> {
    if !checks.is_file() {
        return Err(format!("no bundle checks at {}", checks.display()));
    }
    let output = Command::new(BASH)
        .args(["-c", PROGRAM, "verify-release"])
        .arg(checks)
        .arg(staged)
        .arg(installed)
        .env_clear()
        .env("PATH", path)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("the bundle checks did not start: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let errors = String::from_utf8_lossy(&output.stderr);
    let reason = errors
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("the bundle checks ended with {}", output.status));
    Err(reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    /// A directory of the test's own, apart from every other module's.
    fn scratch(name: &str) -> PathBuf {
        let directory =
            std::env::temp_dir().join(format!("overcoil-release-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn repository_checks() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bundle-checks.sh")
    }

    /// A stand-in for the script, which records the arguments `verify_release_bundle` gets and
    /// the `PATH` it sees, and refuses when `refuse` is there.
    fn stand_in(directory: &Path) -> PathBuf {
        let checks = directory.join("bundle-checks.sh");
        let text = format!(
            "verify_release_bundle() {{\n\
             printf '%s|%s|%s|%s\\n' \"$1\" \"$2\" \"$3\" \"$PATH\" > '{dir}/called'\n\
             printf 'Gatekeeper accepts %s\\n' \"$1\"\n\
             if [ -e '{dir}/refuse' ]; then\n\
             echo 'an earlier line' >&2\n\
             fail \"$1 is not signed by team ABCDE12345\"\n\
             fi\n\
             }}\n",
            dir = directory.display()
        );
        overcoil_fixtures::executable::write(&checks, &text, 0o644).unwrap();
        checks
    }

    #[test]
    fn a_bundle_the_check_accepts_is_accepted_with_gatekeeper_asked() {
        let directory = scratch("accepted");
        let checks = stand_in(&directory);
        let staged = directory.join("staged/Overcoil.app");
        let installed = Path::new("/Applications/Overcoil.app");
        verify_release(&checks, &staged, installed).unwrap();
        assert_eq!(
            fs::read_to_string(directory.join("called")).unwrap(),
            format!(
                "{}|/Applications/Overcoil.app|assess|{SYSTEM_PATH}\n",
                staged.display()
            )
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn a_refusal_answers_the_checks_last_line() {
        let directory = scratch("refused");
        let checks = stand_in(&directory);
        fs::write(directory.join("refuse"), "").unwrap();
        let staged = directory.join("Overcoil.app");
        assert_eq!(
            verify_release(&checks, &staged, Path::new("/Applications/Overcoil.app")),
            Err(format!(
                "{} is not signed by team ABCDE12345",
                staged.display()
            ))
        );
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn without_the_checks_nothing_is_accepted() {
        let directory = scratch("missing");
        let missing = directory.join("bundle-checks.sh");
        assert_eq!(
            verify_release(
                &missing,
                &directory.join("Overcoil.app"),
                Path::new("/Applications/Overcoil.app")
            ),
            Err(format!("no bundle checks at {}", missing.display()))
        );
        let _ = fs::remove_dir_all(&directory);
    }

    /// The repository's own script: the team is read from the installed app, and Gatekeeper is
    /// asked even though the bundle carries no quarantine attribute, so a bundle it rejects is
    /// refused before anything else is checked.
    #[test]
    fn the_repository_checks_ask_gatekeeper_for_every_staged_bundle() {
        let directory = scratch("gatekeeper");
        let tools = directory.join("bin");
        fs::create_dir_all(&tools).unwrap();
        let log = directory.join("calls");
        let tool = |name: &str, body: &str| {
            overcoil_fixtures::executable::write(
                &tools.join(name),
                &format!(
                    "#!/bin/sh\necho \"{name} $*\" >> '{}'\n{body}\n",
                    log.display()
                ),
                0o755,
            )
            .unwrap();
        };
        tool(
            "codesign",
            "echo TeamIdentifier=ABCDE12345 >&2\necho 'Identifier=dev.overcoil.app' >&2",
        );
        tool("xattr", "exit 0");
        tool("spctl", "exit 3");
        let staged = directory.join("staged/Overcoil.app");
        let installed = directory.join("Applications/Overcoil.app");
        let path = format!("{}:{SYSTEM_PATH}", tools.display());
        let refusal =
            verify_release_on_path(&repository_checks(), &staged, &installed, &path).unwrap_err();
        assert!(
            refusal.starts_with(&format!("Gatekeeper rejects {}", staged.display())),
            "{refusal}"
        );
        let calls = fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains(&format!("codesign -d --verbose=2 {}", installed.display())),
            "{calls}"
        );
        assert!(
            calls.contains(&format!(
                "spctl --assess --type execute {}",
                staged.display()
            )),
            "{calls}"
        );
        let _ = fs::remove_dir_all(&directory);
    }
}
