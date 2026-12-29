//! The programs the app starts itself (`crate::programs`,
//! `spec/decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md`): every launch
//! Fix with and Connect make goes through their starter, with exactly the program, arguments,
//! environment, directory and streams each had before; a starter that refuses, as the disclaimed
//! one does on a macOS without the disclaim call, starts nothing and each launch fails as a
//! program that couldn't start. Every process here is a script this test writes, `/bin/sh`, or a
//! system shell started as Fix with's login shell in a home this test writes.
//! The `macos` module shows each launch, started by the app's own starter, is its own responsible
//! process, as is what it starts.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use overcoil_app::core::{AgentHost, InstallFailure, InstallPhase};
use overcoil_app::fix_with::{
    FixLauncher, FixPlatform, OPEN, PRINT_PATH, System, SystemLauncher, login_path_program,
    open_program, version_program,
};
use overcoil_app::installer::{AgentInstaller, Official, ProcessInstaller};
use overcoil_app::programs::{
    self, Disclaimed, Errors, Input, Program, Started, Starter, inherited, starts_inside,
    working_directory,
};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A folder of scripts, removed when dropped.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let dir = std::env::temp_dir().join(format!(
                "oc-app-programs-{}-{}",
                std::process::id() % 100_000,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("home")).unwrap();
            Self(dir)
        }

        pub fn script(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            overcoil_fixtures::executable::write(&path, text, 0o755).unwrap();
            path
        }

        pub fn home(&self) -> PathBuf {
            self.0.join("home")
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The login shell's `PATH` once its startup files ran, started as detection starts it but in a
    /// home of the test's own, read for at most ten seconds.
    pub fn login_path_in(shell: &Path, home: &Path) -> Option<String> {
        let mut program = login_path_program(shell);
        for (key, value) in [
            ("HOME", home.to_string_lossy().into_owned()),
            ("ZDOTDIR", home.to_string_lossy().into_owned()),
            ("PATH", "/usr/bin:/bin".to_owned()),
        ] {
            program.env.insert(key.to_owned(), value);
        }
        program.env.remove("BASH_ENV");
        program.env.remove("ENV");
        let mut started = Disclaimed.start(&program).unwrap();
        let mut stdout = started.stdout.take().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = io::Read::read_to_string(&mut stdout, &mut text);
            let _ = sender.send(text);
        });
        let Ok(text) = receiver.recv_timeout(std::time::Duration::from_secs(10)) else {
            started.kill();
            let _ = started.wait();
            return None;
        };
        assert!(started.wait().unwrap().success(), "{}", shell.display());
        text.lines().last().map(str::to_owned)
    }

    /// A starter that records every program it is asked for, then starts it with the app's own.
    #[derive(Default)]
    pub struct Recording {
        pub asked: Mutex<Vec<Program>>,
    }

    impl Recording {
        pub fn asked(&self) -> Vec<Program> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl Starter for Recording {
        fn start(&self, program: &Program) -> io::Result<Started> {
            self.asked.lock().unwrap().push(program.clone());
            Disclaimed.start(program)
        }
    }

    /// A starter that refuses, as the disclaimed one does where the disclaim call is missing.
    #[derive(Default)]
    pub struct Refusing {
        pub asked: AtomicUsize,
    }

    impl Starter for Refusing {
        fn start(&self, _program: &Program) -> io::Result<Started> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no disclaim call here",
            ))
        }
    }

    /// The stand-in vendor: a script at an address no test reaches, run by `sh`.
    pub fn stand_in(_host: AgentHost) -> Official {
        Official {
            url: "https://installer.invalid/install.sh",
            shell: "/bin/sh",
            env: &[("OVERCOIL_STAND_IN_VENDOR", "1")],
        }
    }

    /// An installer over a stand-in `curl` that prints `script`, started by `starter`.
    pub fn installer(
        scratch: &Scratch,
        script: &str,
        starter: Arc<dyn Starter>,
    ) -> ProcessInstaller {
        fs::write(scratch.0.join("script.sh"), script).unwrap();
        let curl = scratch.script(
            "curl",
            &format!(
                "#!/bin/sh\ncat '{}'\n",
                scratch.0.join("script.sh").display()
            ),
        );
        ProcessInstaller {
            curl,
            official: stand_in,
            download_bound: std::time::Duration::from_secs(600),
            install_bound: std::time::Duration::from_secs(600),
            passed: vec![("LANG".to_owned(), "en_US.UTF-8".to_owned())],
            starter,
        }
    }

    pub fn install(installer: &ProcessInstaller, home: &Path) -> Result<(), InstallFailure> {
        installer.install(AgentHost::Codex, home, &mut |_: InstallPhase| {})
    }
}

use helpers::*;

#[test]
fn the_inherited_environment_and_directory_are_this_processs_own() {
    let inherited = inherited();
    for (name, value) in std::env::vars() {
        assert_eq!(inherited.get(&name), Some(&value), "{name}");
    }
    assert_eq!(working_directory(), std::env::current_dir().unwrap());
}

#[test]
fn a_status_is_the_programs_own_and_what_it_prints_never_stops_it() {
    let sh = |script: &str, errors| Program {
        executable: PathBuf::from("/bin/sh"),
        args: vec!["-c".to_owned(), script.to_owned()],
        cwd: PathBuf::from("/"),
        env: BTreeMap::from([("ONLY".to_owned(), "this".to_owned())]),
        input: Input::Null,
        errors,
    };
    // More than a pipe holds, on both streams.
    let loud = sh(
        "yes out | head -c 200000; yes err | head -c 200000 >&2; exit 3",
        Errors::Piped,
    );
    assert_eq!(
        programs::status(&Disclaimed, &loud).unwrap().code(),
        Some(3)
    );
    // Exactly its environment and its directory, and end of file on its standard input.
    let exact = sh(
        "[ \"$ONLY\" = this ] && [ \"$(pwd)\" = / ] && [ -z \"$HOME\" ] && ! read -r line",
        Errors::Discarded,
    );
    assert!(programs::status(&Disclaimed, &exact).unwrap().success());
    let missing = Program {
        executable: PathBuf::from("/nonexistent/overcoil-test-program"),
        ..exact
    };
    assert!(programs::status(&Disclaimed, &missing).is_err());
}

#[test]
fn fix_withs_login_shell_version_probe_and_open_each_go_through_its_starter() {
    let scratch = Scratch::new();
    let shell = scratch.script("shell", "#!/bin/sh\necho /opt/fake/bin\n");
    let program = scratch.script("program", "#!/bin/sh\necho 1.0\n");
    let open = scratch.script("open", "#!/bin/sh\nexit 0\n");
    let recording = Arc::new(Recording::default());
    let system = System {
        shell: Some(shell.clone()),
        starter: recording.clone(),
    };
    assert_eq!(system.login_path().as_deref(), Some("/opt/fake/bin"));
    assert!(system.answers_version(&program));
    let launcher = SystemLauncher {
        folder: scratch.0.clone(),
        open: open.clone(),
        starter: recording.clone(),
    };
    let arguments = vec!["-a".to_owned(), "/Applications/Some.app".to_owned()];
    assert!(launcher.open(&arguments));
    assert_eq!(
        recording.asked(),
        vec![
            login_path_program(&shell),
            version_program(&program),
            open_program(&open, &arguments),
        ]
    );
    // Each is what the standard library started before: the app's own environment and working
    // directory, the null device on standard input and standard error discarded.
    let login = login_path_program(&shell);
    assert_eq!(login.args, ["-i", "-l", "-c", PRINT_PATH]);
    assert_eq!(version_program(&program).args, ["--version"]);
    assert_eq!(open_program(&open, &arguments).args, arguments);
    for asked in recording.asked() {
        assert_eq!(asked.env, inherited());
        assert_eq!(asked.cwd, working_directory());
        assert_eq!(asked.input, Input::Null);
        assert_eq!(asked.errors, Errors::Discarded);
    }
    // The real ones start the system's `open` with the app's own starter.
    assert_eq!(SystemLauncher::new().open, PathBuf::from(OPEN));
}

/// A terminal starts an interactive login shell, and the line that adds `~/.local/bin` to `PATH`
/// often sits in a file only an interactive shell reads, so detection's login shell is
/// interactive too: bash's profile here adds its folder only while `$-` holds `i`, and zsh, the
/// macOS default, reads `.zshrc`.
#[test]
fn the_login_shell_reads_what_a_terminals_shell_reads() {
    let scratch = Scratch::new();
    let home = scratch.home();
    fs::write(
        home.join(".bash_profile"),
        "case $- in *i*) PATH=\"$HOME/.local/bin:$PATH\" ;; esac\nexport PATH\n",
    )
    .unwrap();
    fs::write(
        home.join(".zshrc"),
        "export PATH=\"$HOME/.local/bin:$PATH\"\n",
    )
    .unwrap();
    let local = home.join(".local").join("bin");
    // An interactive shell takes the terminal it finds, so it is started only where the app's
    // starter gives it a session of its own, as it does on macOS.
    if !cfg!(target_os = "macos") {
        eprintln!("SKIPPED: the starter here leaves a shell the test's own terminal");
        return;
    }
    for shell in [PathBuf::from("/bin/bash"), PathBuf::from("/bin/zsh")] {
        let path = login_path_in(&shell, &home).unwrap();
        assert!(
            path.split(':')
                .any(|directory| Path::new(directory) == local),
            "{}: {path}",
            shell.display()
        );
    }
}

#[test]
fn connects_downloader_and_installer_each_go_through_its_starter() {
    let scratch = Scratch::new();
    let recording = Arc::new(Recording::default());
    let installer = installer(&scratch, "exit 0\n", recording.clone());
    assert_eq!(install(&installer, &scratch.home()), Ok(()));
    let official = stand_in(AgentHost::Codex);
    let asked = recording.asked();
    assert_eq!(
        asked,
        vec![
            installer.download_program(official.url, &scratch.home()),
            installer.install_program(&official, &scratch.home()),
        ]
    );
    let (download, install) = (&asked[0], &asked[1]);
    assert_eq!(download.executable, installer.curl);
    assert_eq!(download.args.first().map(String::as_str), Some("--disable"));
    assert_eq!(
        (download.input, download.errors),
        (Input::Null, Errors::Discarded)
    );
    assert_eq!(install.executable, PathBuf::from("/bin/sh"));
    assert!(install.args.is_empty());
    assert_eq!(
        (install.input, install.errors),
        (Input::Piped, Errors::Piped)
    );
    // Both in the login home with the same short environment; the vendor's variable only for the
    // script.
    let home = scratch.home().to_string_lossy().into_owned();
    let short = BTreeMap::from([
        ("HOME".to_owned(), home.clone()),
        ("LANG".to_owned(), "en_US.UTF-8".to_owned()),
        (
            "PATH".to_owned(),
            "/usr/bin:/bin:/usr/sbin:/sbin".to_owned(),
        ),
    ]);
    assert_eq!(download.env, short);
    let mut vendor = short;
    vendor.insert("OVERCOIL_STAND_IN_VENDOR".to_owned(), "1".to_owned());
    assert_eq!(install.env, vendor);
    for program in [download, install] {
        assert_eq!(program.cwd, scratch.home());
    }
}

#[test]
fn a_starter_that_refuses_starts_nothing_and_each_launch_fails_as_one_that_couldnt_start() {
    let scratch = Scratch::new();
    let refusing = Arc::new(Refusing::default());
    let program = scratch.script("program", "#!/bin/sh\necho 1.0\n");
    let system = System {
        shell: Some(scratch.script("shell", "#!/bin/sh\necho /usr/bin\n")),
        starter: refusing.clone(),
    };
    assert_eq!(system.login_path(), None);
    assert!(!system.answers_version(&program));
    let launcher = SystemLauncher {
        folder: scratch.0.clone(),
        open: scratch.script("open", "#!/bin/sh\nexit 0\n"),
        starter: refusing.clone(),
    };
    assert!(!launcher.open(&["-a".to_owned(), "/Applications/Some.app".to_owned()]));
    let installer = installer(&scratch, "touch \"$HOME/ran\"\n", refusing.clone());
    assert_eq!(
        install(&installer, &scratch.home()),
        Err(InstallFailure::NotStarted)
    );
    assert!(!scratch.home().join("ran").exists());
    assert_eq!(refusing.asked.load(Ordering::Relaxed), 4);
}

#[test]
fn a_program_starts_inside_overcoil_when_it_or_its_interpreter_lies_in_an_own_bundle() {
    let scratch = Scratch::new();
    let dir = scratch.0.clone();
    // A bundle counts as Overcoil's when its name says so.
    let own = |bundle: &Path| {
        bundle
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("Overcoil"))
    };
    let bash = scratch.script("Overcoil.app/Contents/Resources/bash/bash", "#!/bin/sh\n");
    let inside = scratch.script("Overcoil.app/Contents/MacOS/tool", "#!/bin/sh\n");
    let elsewhere = scratch.script("Codex.app/Contents/Resources/codex", "#!/bin/sh\n");
    let plain = scratch.script("plain", "#!/bin/sh\necho\n");
    let by_bash = scratch.script("by-bash", &format!("#!{} -e\necho\n", bash.display()));
    let relative = scratch.script("relative", "#!Overcoil.app/Contents/Resources/bash/bash\n");
    let by_nothing = scratch.script("by-nothing", "#!/nonexistent/overcoil-test-shell\n");
    let linked = dir.join("linked");
    std::os::unix::fs::symlink(&inside, &linked).unwrap();
    let linked_bash = dir.join("linked-bash");
    std::os::unix::fs::symlink(&bash, &linked_bash).unwrap();
    let by_linked_bash =
        scratch.script("by-linked-bash", &format!("#!{}\n", linked_bash.display()));
    let root = Path::new("/");
    for (program, cwd, expected) in [
        (plain.as_path(), root, false),
        (Path::new("/bin/sh"), root, false),
        (elsewhere.as_path(), root, false),
        (inside.as_path(), root, true),
        (bash.as_path(), root, true),
        (linked.as_path(), root, true),
        (by_bash.as_path(), root, true),
        (by_linked_bash.as_path(), root, true),
        // A relative interpreter is looked up from the working directory, as the kernel does.
        (relative.as_path(), dir.as_path(), true),
        (relative.as_path(), root, true),
        // Nothing that can't be placed starts.
        (by_nothing.as_path(), root, true),
        (Path::new("/nonexistent/overcoil-test-program"), root, true),
    ] {
        assert_eq!(
            starts_inside(program, cwd, &own),
            expected,
            "{} from {}",
            program.display(),
            cwd.display()
        );
    }
}

/// The app's own starter on this Mac. Each stand-in writes its process ID and waits for the test
/// to look before it ends, so the test reads the responsible process of a live process. Nothing
/// reads a protected location, so the privacy checks are never reached; that the disclaim keeps
/// Overcoil's grant from a login shell is the release walk's `fix-with-disclaimed` run.
#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use overcoil_platform_macos::spawn::responsible_pid;
    use std::time::{Duration, Instant};

    #[cfg(test)]
    mod looking {
        use super::*;

        /// Shell lines that write this process's ID to `<name>.pid` in `dir` and wait, at most 4 seconds,
        /// for `go-<name>` there, which [`go`] writes.
        pub fn report(dir: &Path, name: &str) -> String {
            format!(
                "echo $$ > '{dir}/{name}.tmp' && mv '{dir}/{name}.tmp' '{dir}/{name}.pid'\ni=0; while [ ! -e '{dir}/go-{name}' ] && [ $i -lt 200 ]; do sleep 0.02; i=$((i+1)); done\n",
                dir = dir.display()
            )
        }

        /// Lets the stand-ins that reported as `names` go on.
        pub fn go(dir: &Path, names: &[&str]) {
            for name in names {
                fs::write(dir.join(format!("go-{name}")), "").unwrap();
            }
        }

        /// The process ID a stand-in wrote to `name`, once it has.
        pub fn reported(dir: &Path, name: &str) -> u32 {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                if let Ok(text) = fs::read_to_string(dir.join(format!("{name}.pid"))) {
                    return text.trim().parse().unwrap();
                }
                assert!(Instant::now() < deadline, "{name} never reported");
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        /// Asserts `pid` is its own responsible process, and that each of `children` is `pid`'s.
        pub fn disclaimed(pid: u32, children: &[u32]) {
            assert_ne!(pid, std::process::id());
            assert_eq!(
                responsible_pid(pid),
                Some(pid),
                "the program is its own responsible process"
            );
            for child in children {
                assert_eq!(
                    responsible_pid(*child),
                    Some(pid),
                    "what the program starts is the program's"
                );
            }
        }
    }

    use looking::*;

    #[test]
    #[ignore = "starts processes with the disclaimed spawn; make test-macos runs it"]
    fn the_login_shell_and_what_its_startup_files_start_are_their_own_responsible_processes() {
        let scratch = Scratch::new();
        let dir = scratch.0.clone();
        // A startup file's program, as `~/.zprofile` might start one.
        let started = scratch.script("started", &format!("#!/bin/sh\n{}", report(&dir, "child")));
        let shell = scratch.script(
            "shell",
            &format!(
                "#!/bin/sh\n'{started}' &\n{}wait\necho /opt/fake/bin\n",
                report(&dir, "shell"),
                started = started.display()
            ),
        );
        // The app's own starter, as `System::new` makes it.
        let system = System {
            shell: Some(shell),
            ..System::new()
        };
        let looking = std::thread::spawn(move || system.login_path());
        let (shell, child) = (reported(&dir, "shell"), reported(&dir, "child"));
        disclaimed(shell, &[child]);
        go(&dir, &["shell", "child"]);
        assert_eq!(looking.join().unwrap().as_deref(), Some("/opt/fake/bin"));
    }

    #[test]
    #[ignore = "starts processes with the disclaimed spawn; make test-macos runs it"]
    fn the_version_probe_is_its_own_responsible_process() {
        let scratch = Scratch::new();
        let dir = scratch.0.clone();
        let program = scratch.script(
            "codex",
            &format!("#!/bin/sh\n{}echo 1.0\n", report(&dir, "program")),
        );
        let system = System::new();
        let asking = std::thread::spawn(move || system.answers_version(&program));
        disclaimed(reported(&dir, "program"), &[]);
        go(&dir, &["program"]);
        assert!(asking.join().unwrap());
    }

    /// A test binary has no team, so it can tell no bundle from Overcoil's, and the real starter
    /// starts no program inside one, as Overcoil's own would refuse one inside its bundle.
    #[test]
    #[ignore = "reads code signatures through the macOS adapter; make test-macos runs it"]
    fn the_app_never_starts_a_program_from_inside_a_bundle_it_cant_tell_from_its_own() {
        let scratch = Scratch::new();
        let ran = format!("#!/bin/sh\ntouch '{}/ran'\necho 1.0\n", scratch.0.display());
        let bundled = scratch.script("Codex.app/Contents/Resources/codex", &ran);
        let system = System::new();
        assert!(!system.answers_version(&bundled));
        assert!(!scratch.0.join("ran").exists(), "nothing started");
        let outside = scratch.script("codex", &ran);
        assert!(system.answers_version(&outside));
        assert!(scratch.0.join("ran").exists());
    }

    #[test]
    #[ignore = "starts processes with the disclaimed spawn; make test-macos runs it"]
    fn open_is_its_own_responsible_process() {
        let scratch = Scratch::new();
        let dir = scratch.0.clone();
        let open = scratch.script("open", &format!("#!/bin/sh\n{}", report(&dir, "open")));
        let launcher = SystemLauncher {
            folder: dir.clone(),
            open,
            ..SystemLauncher::new()
        };
        let opening = std::thread::spawn(move || launcher.open(&["-a".to_owned(), "x".to_owned()]));
        disclaimed(reported(&dir, "open"), &[]);
        go(&dir, &["open"]);
        assert!(opening.join().unwrap());
    }

    #[test]
    #[ignore = "starts processes with the disclaimed spawn; make test-macos runs it"]
    fn the_downloader_the_installer_and_what_it_starts_are_their_own_responsible_processes() {
        let scratch = Scratch::new();
        let dir = scratch.0.clone();
        let started = scratch.script("started", &format!("#!/bin/sh\n{}", report(&dir, "child")));
        // The vendor's script starts a program of its own, as the real ones start their download.
        let script = format!(
            "'{started}' &\n{}wait\nexit 0\n",
            report(&dir, "script"),
            started = started.display()
        );
        let mut installer = installer(&scratch, &script, Arc::new(Disclaimed));
        // The downloader reports too, then prints the script.
        installer.curl = scratch.script(
            "reporting-curl",
            &format!(
                "#!/bin/sh\n{}cat '{}'\n",
                report(&dir, "curl"),
                dir.join("script.sh").display()
            ),
        );
        // The app's own starter, as `ProcessInstaller::system` makes it.
        installer.starter = ProcessInstaller::system().starter;
        let home = scratch.home();
        let installing = std::thread::spawn(move || install(&installer, &home));
        disclaimed(reported(&dir, "curl"), &[]);
        go(&dir, &["curl"]);
        let (script, child) = (reported(&dir, "script"), reported(&dir, "child"));
        disclaimed(script, &[child]);
        go(&dir, &["script", "child"]);
        assert_eq!(installing.join().unwrap(), Ok(()));
    }
}
