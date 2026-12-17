//! What every launch of an installed copy makes sure of beside the bundle, so Overcoil installed
//! by a Homebrew cask or a download ends the same as one `scripts/install.sh` installed
//! (`spec/storage/layout.md`, installing;
//! `spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md`, point 6):
//!
//! - the link `~/.local/bin/overcoil` to this copy's command-line tool, which the Raycast shims
//!   and the Stream Deck plugin start, made when nothing is at the path and remade only when it
//!   is a link into the other installed location and that location holds no command-line tool;
//!   anything else at the path is the person's and stays;
//! - the bundle and its runtime helper registered with Launch Services, which the Dock, Finder
//!   and notifications take their icon from, as `lsregister -f` within [`REGISTER_WAIT`].
//!
//! The background item and the app's own login item are the core's, at its first read
//! (`crate::background`). [`settle`] runs off the main thread, shows nothing and says one line
//! per step on standard error; a step that fails is said and stops nothing. Only the installed
//! copy runs it (`core::placement`).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::core::placement::installed_locations;
use crate::core::strings;

/// The link's place in the login home, as `scripts/install.sh` makes it.
pub const LINK: &str = ".local/bin/overcoil";

/// The command-line tool inside a bundle.
pub const CLI_IN_BUNDLE: &str = "Contents/Helpers/overcoil";

/// The runtime helper inside a bundle.
pub const HELPER_IN_BUNDLE: &str = "Contents/Library/LoginItems/OvercoilRuntime.app";

/// Where `lsregister` is, inside the LaunchServices framework rather than on `PATH`.
pub const LSREGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

/// How long the registration may take, as `scripts/bundle-checks.sh` bounds it.
pub const REGISTER_WAIT: Duration = Duration::from_secs(30);

/// What the link step found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkOutcome {
    /// Nothing was at the path, so the link was made, with its folder.
    Made,
    /// The link pointed into the other installed location, which holds no command-line tool, so
    /// it was made again for this copy.
    Remade,
    /// The link already points at this copy's tool.
    Present,
    /// Something else is at the path, which stays.
    Left,
}

/// Makes sure `home`'s link names the tool of the bundle at `bundle`, an installed location.
pub fn ensure_link(bundle: &Path, home: &Path) -> io::Result<LinkOutcome> {
    let link = home.join(LINK);
    let tool = bundle.join(CLI_IN_BUNDLE);
    let found = match std::fs::symlink_metadata(&link) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(folder) = link.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::os::unix::fs::symlink(&tool, &link)?;
            return Ok(LinkOutcome::Made);
        }
        Err(error) => return Err(error),
    };
    if !found.file_type().is_symlink() {
        return Ok(LinkOutcome::Left);
    }
    let target = std::fs::read_link(&link)?;
    if target == tool {
        return Ok(LinkOutcome::Present);
    }
    let into_other = other_tools(bundle, home).any(|other| other == target);
    if into_other && std::fs::symlink_metadata(&target).is_err() {
        // Made beside its final name and renamed into place, so the path never stays empty.
        let staged = link.with_file_name(format!(".overcoil.linking.{}", std::process::id()));
        let _ = std::fs::remove_file(&staged);
        std::os::unix::fs::symlink(&tool, &staged)?;
        if let Err(error) = std::fs::rename(&staged, &link) {
            let _ = std::fs::remove_file(&staged);
            return Err(error);
        }
        return Ok(LinkOutcome::Remade);
    }
    Ok(LinkOutcome::Left)
}

/// The command-line tool of each installed location but `bundle`'s.
fn other_tools<'a>(bundle: &'a Path, home: &Path) -> impl Iterator<Item = PathBuf> + 'a {
    installed_locations(Some(home))
        .into_iter()
        .filter(move |location| location != bundle)
        .map(|location| location.join(CLI_IN_BUNDLE))
}

/// Registers a bundle and its runtime helper with Launch Services, as a platform does it.
pub trait Registrar {
    /// `Ok` once both are registered; the reason otherwise, for standard error.
    fn register(&self, bundle: &Path, helper: &Path) -> Result<(), String>;
}

/// `lsregister -f` on the bundle and its helper, killed when it runs past its bound.
#[derive(Debug, Clone)]
pub struct LsRegister {
    pub program: PathBuf,
    pub bound: Duration,
}

impl Default for LsRegister {
    fn default() -> Self {
        Self {
            program: PathBuf::from(LSREGISTER),
            bound: REGISTER_WAIT,
        }
    }
}

impl Registrar for LsRegister {
    fn register(&self, bundle: &Path, helper: &Path) -> Result<(), String> {
        let mut child = Command::new(&self.program)
            .arg("-f")
            .arg(bundle)
            .arg(helper)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| strings::registration_did_not_start(&error.to_string()))?;
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return Err(strings::registration_refused(&status.to_string())),
                Ok(None) if started.elapsed() >= self.bound => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(strings::registration_timed_out(self.bound.as_secs()));
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(error) => return Err(strings::registration_refused(&error.to_string())),
            }
        }
    }
}

/// The launch's steps for the installed copy at `bundle` in the login home `home`, each said in
/// one line through `say`.
pub fn settle(bundle: &Path, home: &Path, registrar: &dyn Registrar, say: &mut dyn FnMut(&str)) {
    let link = home.join(LINK);
    let line = match ensure_link(bundle, home) {
        Ok(LinkOutcome::Made) => strings::cli_link_made(&link),
        Ok(LinkOutcome::Remade) => strings::cli_link_remade(&link),
        Ok(LinkOutcome::Present) => strings::cli_link_present(&link),
        Ok(LinkOutcome::Left) => strings::cli_link_left(&link),
        Err(error) => strings::cli_link_failed(&link, &error.to_string()),
    };
    say(&line);
    let line = match registrar.register(bundle, &bundle.join(HELPER_IN_BUNDLE)) {
        Ok(()) => strings::registered_with_launch_services(bundle),
        Err(reason) => strings::not_registered_with_launch_services(bundle, &reason),
    };
    say(&line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    /// A login home of the test's own, apart from every other module's.
    fn home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!(
            "overcoil-installation-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        home
    }

    fn link_of(home: &Path) -> PathBuf {
        home.join(LINK)
    }

    #[test]
    fn the_link_is_made_with_its_folder_when_nothing_is_there() {
        let home = home("made");
        let bundle = home.join("Applications/Overcoil.app");
        assert_eq!(ensure_link(&bundle, &home).unwrap(), LinkOutcome::Made);
        assert_eq!(
            fs::read_link(link_of(&home)).unwrap(),
            bundle.join(CLI_IN_BUNDLE)
        );
        // Every later launch finds it in place.
        assert_eq!(ensure_link(&bundle, &home).unwrap(), LinkOutcome::Present);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_link_into_the_other_location_without_a_tool_is_made_again() {
        let home = home("remade");
        // install.sh put the copy in ~/Applications, and a cask now puts one in /Applications.
        let old = home.join("Applications/Overcoil.app").join(CLI_IN_BUNDLE);
        fs::create_dir_all(link_of(&home).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&old, link_of(&home)).unwrap();
        let bundle = Path::new("/Applications/Overcoil.app");
        assert_eq!(ensure_link(bundle, &home).unwrap(), LinkOutcome::Remade);
        assert_eq!(
            fs::read_link(link_of(&home)).unwrap(),
            bundle.join(CLI_IN_BUNDLE)
        );
        let names: Vec<_> = fs::read_dir(link_of(&home).parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["overcoil"], "nothing staged is left");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_link_into_the_other_location_that_holds_a_tool_is_left() {
        let home = home("other-installed");
        let other = home.join("Applications/Overcoil.app").join(CLI_IN_BUNDLE);
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&other, "tool").unwrap();
        fs::create_dir_all(link_of(&home).parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&other, link_of(&home)).unwrap();
        let bundle = Path::new("/Applications/Overcoil.app");
        assert_eq!(ensure_link(bundle, &home).unwrap(), LinkOutcome::Left);
        assert_eq!(fs::read_link(link_of(&home)).unwrap(), other);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn anything_else_at_the_path_is_left() {
        let home = home("left");
        let bundle = home.join("Applications/Overcoil.app");
        fs::create_dir_all(link_of(&home).parent().unwrap()).unwrap();
        // A link of the person's, even one whose target is gone.
        std::os::unix::fs::symlink("/opt/elsewhere/overcoil", link_of(&home)).unwrap();
        assert_eq!(ensure_link(&bundle, &home).unwrap(), LinkOutcome::Left);
        assert_eq!(
            fs::read_link(link_of(&home)).unwrap(),
            Path::new("/opt/elsewhere/overcoil")
        );
        // A file.
        fs::remove_file(link_of(&home)).unwrap();
        fs::write(link_of(&home), "mine").unwrap();
        assert_eq!(ensure_link(&bundle, &home).unwrap(), LinkOutcome::Left);
        assert_eq!(fs::read_to_string(link_of(&home)).unwrap(), "mine");
        let _ = fs::remove_dir_all(&home);
    }

    struct FakeRegistrar {
        answer: Result<(), String>,
        asked: RefCell<Vec<(PathBuf, PathBuf)>>,
    }

    impl Registrar for FakeRegistrar {
        fn register(&self, bundle: &Path, helper: &Path) -> Result<(), String> {
            self.asked
                .borrow_mut()
                .push((bundle.to_path_buf(), helper.to_path_buf()));
            self.answer.clone()
        }
    }

    #[test]
    fn settling_says_one_line_per_step_and_a_failure_stops_nothing() {
        let home = home("settle");
        let bundle = home.join("Applications/Overcoil.app");
        // The link's folder is a file, so the link can't be made; the registration still runs.
        fs::write(home.join(".local"), "").unwrap();
        let registrar = FakeRegistrar {
            answer: Err("lsregister ended with exit status: 1".to_owned()),
            asked: RefCell::new(Vec::new()),
        };
        let mut lines = Vec::new();
        settle(&bundle, &home, &registrar, &mut |line| {
            lines.push(line.to_owned())
        });
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines[0].starts_with(&format!("{} could not be made", link_of(&home).display())),
            "{lines:?}"
        );
        assert!(
            lines[1].contains("lsregister ended with exit status: 1"),
            "{lines:?}"
        );
        assert_eq!(
            *registrar.asked.borrow(),
            [(bundle.clone(), bundle.join(HELPER_IN_BUNDLE))]
        );
        for line in &lines {
            assert!(
                overcoil_fixtures::words::straight_apostrophe(line).is_none(),
                "{line}"
            );
        }
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn the_registration_is_lsregister_on_the_bundle_and_its_helper() {
        let home = home("lsregister");
        let program = home.join("lsregister");
        let log = home.join("calls");
        overcoil_fixtures::executable::write(
            &program,
            &format!("#!/bin/sh\necho \"$*\" > '{}'\n", log.display()),
            0o755,
        )
        .unwrap();
        let registrar = LsRegister {
            program: program.clone(),
            bound: Duration::from_secs(3600),
        };
        let bundle = Path::new("/Applications/Overcoil.app");
        registrar
            .register(bundle, &bundle.join(HELPER_IN_BUNDLE))
            .unwrap();
        assert_eq!(
            fs::read_to_string(&log).unwrap(),
            format!(
                "-f /Applications/Overcoil.app /Applications/Overcoil.app/{HELPER_IN_BUNDLE}\n"
            )
        );
        // A refusal and a program that isn't there are said.
        overcoil_fixtures::executable::write(&program, "#!/bin/sh\nexit 1\n", 0o755).unwrap();
        assert!(
            registrar
                .register(bundle, &bundle.join(HELPER_IN_BUNDLE))
                .is_err()
        );
        let missing = LsRegister {
            program: home.join("absent"),
            bound: Duration::from_secs(3600),
        };
        assert!(
            missing
                .register(bundle, &bundle.join(HELPER_IN_BUNDLE))
                .is_err()
        );
        let _ = fs::remove_dir_all(&home);
    }

    /// A registration that never ends is killed once its bound passed; the bound is one the
    /// first look already passes, so no test waits on a clock.
    #[test]
    fn a_registration_past_its_bound_is_killed() {
        let home = home("lsregister-bound");
        let program = home.join("lsregister");
        overcoil_fixtures::executable::write(&program, "#!/bin/sh\nexec sleep 3600\n", 0o755)
            .unwrap();
        let registrar = LsRegister {
            program,
            bound: Duration::ZERO,
        };
        let bundle = Path::new("/Applications/Overcoil.app");
        assert_eq!(
            registrar.register(bundle, &bundle.join(HELPER_IN_BUNDLE)),
            Err(strings::registration_timed_out(0))
        );
        let _ = fs::remove_dir_all(&home);
    }
}
