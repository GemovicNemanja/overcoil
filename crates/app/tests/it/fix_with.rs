//! Fix with's detection and plans (`spec/policy/fix-handoff.md`) over a fake platform: the
//! agent programs on the login shell's `PATH` and the Codex app's bundled fallback, the default
//! terminal from Launch Services and the terminal a press opens, the desktop apps, the order of
//! the targets, what each target starts, the paths and links never passed, and the engine
//! invariant that Fix with puts nothing of the run into a program's arguments, a link or a
//! `.command` file and passes no permission mode. The real login shell, Launch Services and
//! every agent and terminal are never started; the `System` checks start only scripts this test
//! writes.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use std::cell::RefCell;

use overcoil_app::core::{
    AgentHost, FixFallback, FixHandoff, FixOutcome, FixTarget, OpenIn, SettingsFixHandoff,
    SettingsFixLine, TerminalApp, strings,
};
use overcoil_app::fix_with::{
    CODEX_APP, CODEX_BUNDLED_PROGRAMS, COMMAND_FILE_TYPE, Fallback, FixLauncher, FixPlatform,
    Handoff, LINK_MAX_BYTES, Launch, SETTINGS_COMMAND_FILE, SHELL_SCRIPT_TYPE, SYSTEM_TERMINAL,
    System, SystemLauncher, ZSH, agent_words, bundle_identifier_of, command_file,
    command_file_name, desktop_link, detect, hand_off, hand_off_settings, plan, plan_settings,
    shell_command, shell_word, terminal_of, terminal_to_open,
};
use overcoil_protocol::ops::AgentTerminal;

#[cfg(test)]
mod helpers {
    use super::*;

    /// A Mac as a test describes it.
    #[derive(Default)]
    pub struct FakeMac {
        pub path: Option<String>,
        pub executables: HashSet<PathBuf>,
        pub handlers: HashMap<String, String>,
        pub applications: HashMap<String, PathBuf>,
        pub schemes: HashSet<String>,
        pub answering: HashSet<PathBuf>,
    }

    impl FakeMac {
        pub fn executable(mut self, path: &str) -> Self {
            self.executables.insert(PathBuf::from(path));
            self
        }

        pub fn application(mut self, identifier: &str, path: &str) -> Self {
            self.applications
                .insert(identifier.to_owned(), PathBuf::from(path));
            self
        }

        pub fn handler(mut self, content_type: &str, identifier: &str) -> Self {
            self.handlers
                .insert(content_type.to_owned(), identifier.to_owned());
            self
        }
    }

    impl FixPlatform for FakeMac {
        fn login_path(&self) -> Option<String> {
            self.path.clone()
        }
        fn is_executable(&self, path: &Path) -> bool {
            self.executables.contains(path)
        }
        fn default_handler(&self, content_type: &str) -> Option<String> {
            self.handlers.get(content_type).cloned()
        }
        fn application(&self, bundle_identifier: &str) -> Option<PathBuf> {
            self.applications.get(bundle_identifier).cloned()
        }
        fn handles_scheme(&self, scheme: &str) -> bool {
            self.schemes.contains(scheme)
        }
        fn answers_version(&self, program: &Path) -> bool {
            self.answering.contains(program)
        }
    }

    pub const CLAUDE: &str = "/Users/someone/.local/bin/claude";
    pub const CODEX: &str = "/opt/homebrew/bin/codex";
    pub const TERMINAL: &str = "/System/Applications/Utilities/Terminal.app";
    pub const ITERM: &str = "/Applications/iTerm.app";
    pub const GHOSTTY: &str = "/Applications/Ghostty.app";
    pub const KITTY: &str = "/Applications/kitty.app";
    pub const WARP: &str = "/Applications/Warp.app";

    /// A Mac with both programs, every terminal, both apps and `default` its default terminal.
    pub fn everything(default: TerminalApp) -> FakeMac {
        let mut mac = FakeMac {
            path: Some("/Users/someone/.local/bin:/opt/homebrew/bin:/usr/bin".to_owned()),
            ..FakeMac::default()
        }
        .executable(CLAUDE)
        .executable(CODEX)
        .application("com.apple.Terminal", TERMINAL)
        .application("com.googlecode.iterm2", ITERM)
        .application("com.mitchellh.ghostty", GHOSTTY)
        .application("net.kovidgoyal.kitty", KITTY)
        .application("dev.warp.Warp-Stable", WARP)
        .handler(COMMAND_FILE_TYPE, bundle_identifier_of(default));
        mac.schemes.insert("claude".to_owned());
        mac.schemes.insert("codex".to_owned());
        mac
    }

    pub fn handoff(host: AgentHost, open_in: OpenIn) -> Handoff {
        Handoff {
            target: FixTarget { host, open_in },
            folder: "/Users/someone/Overcoil/reports".to_owned(),
            title: "Weekly report".to_owned(),
            file: "/Users/someone/Overcoil/reports/weekly-report.md".to_owned(),
            package: "/Users/someone/Library/Application Support/Overcoil/fixes/run_01j8x6a0b2c4d6e8f0g2h4j6k8.json".to_owned(),
            problem: None,
        }
    }

    /// A folder for the scripts the `System` checks start, named apart from every other
    /// module's.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ocfix{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        pub fn script(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            overcoil_fixtures::executable::write(&path, text, 0o755).unwrap();
            path
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}

use helpers::*;

#[test]
fn the_programs_come_from_the_login_shells_path_in_its_order() {
    // The first executable of that name in an absolute directory of the PATH wins; a relative
    // directory and a file that isn't executable are passed over.
    let mac = FakeMac {
        path: Some("bin:/usr/local/bin:/Users/someone/.local/bin:/opt/homebrew/bin".to_owned()),
        ..FakeMac::default()
    }
    .executable("bin/claude")
    .executable("/Users/someone/.local/bin/claude")
    .executable("/opt/homebrew/bin/claude")
    .executable(CODEX);
    let found = detect(&mac);
    assert_eq!(found.claude.as_deref(), Some(Path::new(CLAUDE)));
    assert_eq!(found.codex.as_deref(), Some(Path::new(CODEX)));

    // A login shell that printed nothing within its bound finds no program.
    let silent = FakeMac {
        path: None,
        ..FakeMac::default()
    }
    .executable(CLAUDE);
    assert_eq!(detect(&silent).claude, None);
}

#[test]
fn codex_falls_back_to_the_apps_own_program_only_when_it_answers() {
    let app = "/Applications/Codex.app";
    for place in CODEX_BUNDLED_PROGRAMS {
        let bundled = Path::new(app).join(place);
        let mut mac = FakeMac {
            path: Some("/usr/bin".to_owned()),
            ..FakeMac::default()
        }
        .application(CODEX_APP, app);
        // There, but neither executable nor answering.
        assert_eq!(detect(&mac).codex, None);
        mac.executables.insert(bundled.clone());
        assert_eq!(detect(&mac).codex, None, "it must answer its version");
        mac.answering.insert(bundled.clone());
        assert_eq!(detect(&mac).codex, Some(bundled));
    }
    // The command-line package's launcher comes before the older place, and a program in one
    // place that doesn't answer leaves the other.
    let [package, older] = CODEX_BUNDLED_PROGRAMS.map(|place| Path::new(app).join(place));
    let mut mac = FakeMac {
        path: Some("/usr/bin".to_owned()),
        ..FakeMac::default()
    }
    .application(CODEX_APP, app);
    mac.executables.extend([package.clone(), older.clone()]);
    mac.answering.insert(older.clone());
    assert_eq!(detect(&mac).codex, Some(older.clone()));
    mac.answering.insert(package.clone());
    assert_eq!(detect(&mac).codex, Some(package));
    // One on the PATH comes first.
    mac.path = Some("/opt/homebrew/bin".to_owned());
    mac.executables.insert(PathBuf::from(CODEX));
    assert_eq!(detect(&mac).codex.as_deref(), Some(Path::new(CODEX)));
    // The Claude app puts no claude program anywhere detection looks.
    assert_eq!(detect(&mac).claude, None);
}

#[test]
fn the_default_terminal_is_the_handler_of_a_command_file_or_a_shell_script() {
    for terminal in TerminalApp::ALL {
        assert_eq!(terminal_of(bundle_identifier_of(terminal)), Some(terminal));
        let mac = FakeMac::default().handler(COMMAND_FILE_TYPE, bundle_identifier_of(terminal));
        assert_eq!(detect(&mac).terminal, Some(terminal));
    }
    assert_eq!(
        bundle_identifier_of(TerminalApp::Iterm),
        "com.googlecode.iterm2"
    );
    // The shell script type is asked only when the .command type has no handler.
    let fallback = FakeMac::default().handler(SHELL_SCRIPT_TYPE, "net.kovidgoyal.kitty");
    assert_eq!(detect(&fallback).terminal, Some(TerminalApp::Kitty));
    let both = FakeMac::default()
        .handler(COMMAND_FILE_TYPE, "com.googlecode.iterm2")
        .handler(SHELL_SCRIPT_TYPE, "net.kovidgoyal.kitty");
    assert_eq!(detect(&both).terminal, Some(TerminalApp::Iterm));
    // A handler that isn't a terminal, or none, names no terminal.
    let editor = FakeMac::default().handler(COMMAND_FILE_TYPE, "com.apple.TextEdit");
    assert_eq!(detect(&editor).terminal, None);
    assert_eq!(detect(&FakeMac::default()).terminal, None);
}

#[test]
fn only_what_is_found_is_offered_terminals_first() {
    let all = detect(&everything(TerminalApp::Iterm));
    let target = |host, open_in| FixTarget { host, open_in };
    assert_eq!(
        all.targets(),
        vec![
            target(AgentHost::ClaudeCode, OpenIn::Terminal),
            target(AgentHost::Codex, OpenIn::Terminal),
            target(AgentHost::ClaudeCode, OpenIn::App),
            target(AgentHost::Codex, OpenIn::App),
        ]
    );
    // The Claude app alone: no Claude Code terminal target.
    let mut mac = FakeMac::default();
    mac.schemes.insert("claude".to_owned());
    assert_eq!(
        detect(&mac).targets(),
        vec![target(AgentHost::ClaudeCode, OpenIn::App)]
    );
    assert!(detect(&FakeMac::default()).targets().is_empty());
}

#[test]
fn both_programs_in_the_local_bin_with_iterm_the_default_are_two_iterm_targets() {
    // Claude Code's and Codex's installers link their programs into ~/.local/bin, which the
    // interactive login shell's PATH holds; iTerm opens .command files; no desktop app claims
    // either link scheme.
    let home = "/Users/someone/.local/bin";
    let mac = FakeMac {
        path: Some(format!("{home}:/usr/local/bin:/usr/bin:/bin")),
        ..FakeMac::default()
    }
    .executable(&format!("{home}/claude"))
    .executable(&format!("{home}/codex"))
    .application("com.googlecode.iterm2", ITERM)
    .handler(COMMAND_FILE_TYPE, "com.googlecode.iterm2");
    let found = detect(&mac);
    assert_eq!(found.terminal, Some(TerminalApp::Iterm));
    let labels: Vec<String> = found
        .targets()
        .into_iter()
        .map(|target| strings::fix_target_label(target, TerminalApp::Iterm))
        .collect();
    assert_eq!(labels, ["Claude Code in iTerm", "Codex in iTerm"]);

    // An app target is offered only once an application claims its scheme, beside the
    // terminal targets.
    let mut with_app = mac;
    with_app.schemes.insert("codex".to_owned());
    let labels: Vec<String> = detect(&with_app)
        .targets()
        .into_iter()
        .map(|target| strings::fix_target_label(target, TerminalApp::Iterm))
        .collect();
    assert_eq!(
        labels,
        ["Claude Code in iTerm", "Codex in iTerm", "ChatGPT app"]
    );
}

#[test]
fn the_terminal_opened_is_the_named_one_then_the_default_then_terminal() {
    let mac = everything(TerminalApp::Iterm);
    let opened = |setting, detected| terminal_to_open(&mac, setting, detected);
    assert_eq!(
        opened(AgentTerminal::Default, Some(TerminalApp::Iterm)),
        (TerminalApp::Iterm, PathBuf::from(ITERM))
    );
    assert_eq!(
        opened(AgentTerminal::Kitty, Some(TerminalApp::Iterm)),
        (TerminalApp::Kitty, PathBuf::from(KITTY))
    );
    assert_eq!(
        opened(AgentTerminal::Default, None),
        (TerminalApp::Terminal, PathBuf::from(TERMINAL))
    );
    // A terminal named or detected but not installed opens Terminal.
    let bare = FakeMac::default().application("com.apple.Terminal", TERMINAL);
    for (setting, detected) in [
        (AgentTerminal::Ghostty, None),
        (AgentTerminal::Default, Some(TerminalApp::Warp)),
    ] {
        assert_eq!(
            terminal_to_open(&bare, setting, detected),
            (TerminalApp::Terminal, PathBuf::from(TERMINAL))
        );
    }
    // Terminal itself where macOS keeps it, when Launch Services doesn't name it.
    assert_eq!(
        terminal_to_open(&FakeMac::default(), AgentTerminal::Default, None),
        (TerminalApp::Terminal, PathBuf::from(SYSTEM_TERMINAL))
    );
}

#[test]
fn each_terminal_starts_the_agent_its_own_way() {
    let claude = handoff(AgentHost::ClaudeCode, OpenIn::Terminal);
    let prompt = claude.prompt();
    let command = format!(
        "cd -- '{}' && exec '{CLAUDE}' {}",
        claude.folder,
        shell_word(&prompt)
    );
    assert_eq!(
        shell_command(
            AgentHost::ClaudeCode,
            Path::new(CLAUDE),
            &claude.folder,
            &prompt
        ),
        command
    );
    for (default, app) in [
        (TerminalApp::Terminal, TERMINAL),
        (TerminalApp::Iterm, ITERM),
    ] {
        let mac = everything(default);
        assert_eq!(
            plan(&mac, &detect(&mac), AgentTerminal::Default, &claude),
            Ok(Launch::CommandFile {
                app: PathBuf::from(app),
                text: format!("#!{ZSH} -l\nrm -f -- \"$0\"\n{command}\n"),
            })
        );
    }
    let mac = everything(TerminalApp::Ghostty);
    assert_eq!(
        plan(&mac, &detect(&mac), AgentTerminal::Default, &claude),
        Ok(Launch::Open {
            arguments: vec![
                "-na".to_owned(),
                GHOSTTY.to_owned(),
                "--args".to_owned(),
                "-e".to_owned(),
                ZSH.to_owned(),
                "-lc".to_owned(),
                command.clone(),
            ],
        })
    );
    let mac = everything(TerminalApp::Kitty);
    assert_eq!(
        plan(&mac, &detect(&mac), AgentTerminal::Default, &claude),
        Ok(Launch::Open {
            arguments: vec![
                "-na".to_owned(),
                KITTY.to_owned(),
                "--args".to_owned(),
                ZSH.to_owned(),
                "-lc".to_owned(),
                command.clone(),
            ],
        })
    );
    let mac = everything(TerminalApp::Warp);
    assert_eq!(
        plan(&mac, &detect(&mac), AgentTerminal::Default, &claude),
        Ok(Launch::CopyAndOpen {
            app: PathBuf::from(WARP),
            command: command.clone(),
        })
    );
    // Codex takes the folder with -C.
    let codex = handoff(AgentHost::Codex, OpenIn::Terminal);
    assert_eq!(
        shell_command(AgentHost::Codex, Path::new(CODEX), &codex.folder, &prompt),
        format!(
            "cd -- '{0}' && exec '{CODEX}' '-C' '{0}' {1}",
            codex.folder,
            shell_word(&prompt)
        )
    );
}

#[test]
fn desktop_apps_get_a_link_that_fills_in_a_new_session() {
    let mac = everything(TerminalApp::Terminal);
    let found = detect(&mac);
    let claude = handoff(AgentHost::ClaudeCode, OpenIn::App);
    let Ok(Launch::Link { link }) = plan(&mac, &found, AgentTerminal::Default, &claude) else {
        panic!("a link");
    };
    assert!(link.starts_with("claude://code/new?q=The%20Overcoil%20command%20"));
    assert!(link.ends_with("&folder=%2FUsers%2Fsomeone%2FOvercoil%2Freports"));
    let codex = handoff(AgentHost::Codex, OpenIn::App);
    let Ok(Launch::Link { link }) = plan(&mac, &found, AgentTerminal::Default, &codex) else {
        panic!("a link");
    };
    assert!(link.starts_with("codex://new?prompt=The%20Overcoil%20command%20"));
    assert!(link.ends_with("&path=%2FUsers%2Fsomeone%2FOvercoil%2Freports"));
    // Every reserved byte is encoded, so a value can't end the link early or add a member.
    assert_eq!(
        desktop_link(AgentHost::Codex, "a&b=c#d?e/f g\u{201c}", "/x"),
        "codex://new?prompt=a%26b%3Dc%23d%3Fe%2Ff%20g%E2%80%9C&path=%2Fx"
    );
}

#[test]
fn a_link_past_its_bound_or_a_path_with_a_control_character_is_never_passed() {
    let mac = everything(TerminalApp::Iterm);
    let found = detect(&mac);
    let mut codex = handoff(AgentHost::Codex, OpenIn::App);
    // Grow the folder until the link is exactly at the bound: it opens; one byte more doesn't.
    let base = desktop_link(AgentHost::Codex, &codex.prompt(), &codex.folder).len();
    codex.folder.push_str(&"a".repeat(LINK_MAX_BYTES - base));
    let Ok(Launch::Link { link }) = plan(&mac, &found, AgentTerminal::Default, &codex) else {
        panic!("a link at the bound opens");
    };
    assert_eq!(link.len(), LINK_MAX_BYTES);
    codex.folder.push('a');
    assert_eq!(
        plan(&mac, &found, AgentTerminal::Default, &codex),
        Err(Fallback::LinkTooLong)
    );
    // A terminal target has no link, so the same folder is passed there.
    codex.target.open_in = OpenIn::Terminal;
    assert!(plan(&mac, &found, AgentTerminal::Default, &codex).is_ok());

    for host in AgentHost::ALL {
        for open_in in [OpenIn::Terminal, OpenIn::App] {
            for broken in ["\n", "\u{7}", "\u{9b}"] {
                for field in 0..3 {
                    let mut handoff = handoff(host, open_in);
                    let path = match field {
                        0 => &mut handoff.folder,
                        1 => &mut handoff.file,
                        _ => &mut handoff.package,
                    };
                    path.push_str(broken);
                    assert_eq!(
                        plan(&mac, &found, AgentTerminal::Default, &handoff),
                        Err(Fallback::ControlCharacter),
                        "{field} {broken:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_target_that_isnt_found_falls_back() {
    let mac = FakeMac::default().application("com.apple.Terminal", TERMINAL);
    let found = detect(&mac);
    for host in AgentHost::ALL {
        for open_in in [OpenIn::Terminal, OpenIn::App] {
            assert_eq!(
                plan(
                    &mac,
                    &found,
                    AgentTerminal::Default,
                    &handoff(host, open_in)
                ),
                Err(Fallback::NotFound)
            );
        }
    }
    // The detection a plan is given decides, never an earlier one.
    let mut stale = detect(&everything(TerminalApp::Iterm));
    stale.claude = None;
    assert_eq!(
        plan(
            &mac,
            &stale,
            AgentTerminal::Default,
            &handoff(AgentHost::ClaudeCode, OpenIn::Terminal)
        ),
        Err(Fallback::NotFound)
    );
}

#[test]
fn every_path_a_shell_receives_is_one_word() {
    let scratch = Scratch::new();
    for text in [
        "/Users/someone/My Commands",
        "/tmp/it's here",
        "/tmp/$(touch nope)`touch nope`;rm -rf x",
        "/tmp/\"quoted\" \\ back",
        "/tmp/\u{201c}curly\u{201d} and \u{2019}",
        "-n",
    ] {
        let script = format!("#!/bin/sh\nprintf '%s' {}\n", shell_word(text));
        let path = scratch.script("echo-word", &script);
        let output = std::process::Command::new(&path).output().unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8(output.stdout).unwrap(), text, "{text}");
    }
    assert!(!scratch.0.join("nope").exists());
}

/// The engine invariant (`ARCHITECTURE.md` §10.2): Fix with puts no run output, input or secret into a
/// program's arguments, a link or a `.command` file, and passes no permission mode. A plan is
/// built from a `Handoff`, which holds no output, input or secret, so what it carries is the
/// fixed structure and the handoff's paths and title alone: the agent is started with exactly
/// its program and the fix prompt, and Codex with `-C` and the folder too, and the fix prompt
/// names the package file, the command's title and its file and nothing else.
#[test]
fn fix_with_passes_nothing_of_the_run_and_no_permission_mode() {
    // The prompt is fixed words around the three values.
    let prompt = strings::fix_prompt("<package>", "<title>", "<file>", None);
    let fixed = prompt
        .replace("<package>", "")
        .replace("<title>", "")
        .replace("<file>", "");
    assert_eq!(
        fixed,
        "The Overcoil command \u{201c}\u{201d} failed. Read its repair package at  and propose a fix to the command file ."
    );
    // With the run's problem, the prompt names its ID and the command line that reads it, too.
    let named = strings::fix_prompt("<package>", "<title>", "<file>", Some("<problem>"));
    assert_eq!(
        named
            .replace("<package>", "")
            .replace("<title>", "")
            .replace("<file>", "")
            .replace("<problem>", ""),
        "The Overcoil command \u{201c}\u{201d} failed. Overcoil logged the failure as problem : read it with `overcoil problems show `. Read its repair package at  and propose a fix to the command file ."
    );
    let sample = handoff(AgentHost::ClaudeCode, OpenIn::Terminal);
    assert_eq!(
        sample.prompt(),
        strings::fix_prompt(&sample.package, &sample.title, &sample.file, None)
    );
    assert!(sample.prompt().contains(&sample.package));

    // The words each agent is started with, exactly.
    let prompt = sample.prompt();
    assert_eq!(
        agent_words(
            AgentHost::ClaudeCode,
            Path::new(CLAUDE),
            &sample.folder,
            &prompt
        ),
        vec![CLAUDE.to_owned(), prompt.clone()]
    );
    assert_eq!(
        agent_words(AgentHost::Codex, Path::new(CODEX), &sample.folder, &prompt),
        vec![
            CODEX.to_owned(),
            "-C".to_owned(),
            sample.folder.clone(),
            prompt.clone()
        ]
    );

    // Every plan, for every target and terminal, carries only the structure, the paths it was
    // given, the programs and applications found, and the prompt.
    let flags = [
        "--dangerously-skip-permissions",
        "--permission-mode",
        "--allowedTools",
        "--mcp-config",
        "--yolo",
        "--full-auto",
        "--ask-for-approval",
        "--sandbox",
        "--dangerously-bypass-approvals-and-sandbox",
    ];
    for default in TerminalApp::ALL {
        let mac = everything(default);
        let found = detect(&mac);
        for host in AgentHost::ALL {
            for open_in in [OpenIn::Terminal, OpenIn::App] {
                let handoff = handoff(host, open_in);
                let prompt = handoff.prompt();
                let launch = plan(&mac, &found, AgentTerminal::Default, &handoff).unwrap();
                let program = found.program(host).unwrap();
                let command = shell_command(host, program, &handoff.folder, &prompt);
                let carried: Vec<String> = match &launch {
                    Launch::CommandFile { text, .. } => {
                        assert_eq!(*text, command_file(&command));
                        vec![text.clone()]
                    }
                    Launch::Open { arguments } => {
                        assert_eq!(arguments.last(), Some(&command));
                        arguments.clone()
                    }
                    Launch::CopyAndOpen {
                        command: copied, ..
                    } => {
                        assert_eq!(*copied, command);
                        vec![copied.clone()]
                    }
                    Launch::Link { link } => {
                        assert_eq!(*link, desktop_link(host, &prompt, &handoff.folder));
                        vec![link.clone()]
                    }
                };
                for text in &carried {
                    for flag in flags {
                        assert!(!text.contains(flag), "{flag} in {text}");
                    }
                }
            }
        }
    }
}

/// A hand-off that names the run's problem carries it in the prompt, and only there: the
/// terminal's command keeps the prompt one single-quoted word, backquotes and all, and the link
/// percent-encodes it.
#[test]
fn the_runs_problem_travels_in_the_prompt_alone() {
    const PROBLEM: &str = "prb_01j8x6a0b2c4d6e8f0g2h4j6k8";
    let mac = everything(TerminalApp::Terminal);
    let found = detect(&mac);
    let mut named = handoff(AgentHost::ClaudeCode, OpenIn::Terminal);
    named.problem = Some(PROBLEM.to_owned());
    let prompt = named.prompt();
    assert_eq!(
        prompt,
        strings::fix_prompt(&named.package, &named.title, &named.file, Some(PROBLEM))
    );
    assert!(
        prompt.contains(&format!("`overcoil problems show {PROBLEM}`")),
        "{prompt}"
    );
    let Launch::CommandFile { text, .. } =
        plan(&mac, &found, AgentTerminal::Default, &named).unwrap()
    else {
        panic!("Terminal runs a .command file");
    };
    assert!(text.contains(&shell_word(&prompt)), "{text}");
    named.target.open_in = OpenIn::App;
    let Launch::Link { link } = plan(&mac, &found, AgentTerminal::Default, &named).unwrap() else {
        panic!("the app opens a link");
    };
    assert!(
        link.contains(&format!("%60overcoil%20problems%20show%20{PROBLEM}%60")),
        "{link}"
    );
    assert!(!link.contains('`'), "{link}");
}

#[test]
fn the_system_reads_the_last_line_its_login_shell_prints() {
    let scratch = Scratch::new();
    // A stand-in login shell that prints from its startup files first, as some do, and is
    // started with `-i -l -c` and the command that prints the PATH.
    let shell = scratch.script(
        "shell",
        "#!/bin/sh\n[ \"$1\" = -i ] && [ \"$2\" = -l ] && [ \"$3\" = -c ] && [ \"$4\" = '/usr/bin/printenv PATH' ] || exit 9\necho 'Welcome back'\necho '/opt/fake/bin:/usr/bin'\n",
    );
    let system = System {
        shell: Some(shell),
        ..System::new()
    };
    assert_eq!(
        system.login_path().as_deref(),
        Some("/opt/fake/bin:/usr/bin")
    );
    let failing = System {
        shell: Some(scratch.script("failing", "#!/bin/sh\necho /usr/bin\nexit 1\n")),
        ..System::new()
    };
    assert_eq!(failing.login_path(), None);
    assert_eq!(
        System {
            shell: None,
            ..System::new()
        }
        .login_path(),
        None
    );

    let answers = scratch.script("answers", "#!/bin/sh\n[ \"$1\" = --version ] && echo 1.0\n");
    let refuses = scratch.script("refuses", "#!/bin/sh\nexit 2\n");
    assert!(system.answers_version(&answers));
    assert!(!system.answers_version(&refuses));
    assert!(system.is_executable(&answers));
    let plain = scratch.0.join("plain");
    fs::write(&plain, "").unwrap();
    assert!(!system.is_executable(&plain));
    assert!(!system.is_executable(&scratch.0));
}

#[cfg(test)]
mod launching {
    use super::*;

    /// A launcher that records what it is asked to do and starts nothing.
    #[derive(Default)]
    pub struct FakeLauncher {
        pub written: RefCell<Vec<(String, String)>>,
        pub opened: RefCell<Vec<Vec<String>>>,
        pub write_fails: bool,
        pub open_fails: bool,
    }

    impl FixLauncher for FakeLauncher {
        fn write_command_file(&self, name: &str, text: &str) -> std::io::Result<PathBuf> {
            if self.write_fails {
                return Err(std::io::Error::other("refused"));
            }
            self.written
                .borrow_mut()
                .push((name.to_owned(), text.to_owned()));
            Ok(Path::new("/private/var/folders/xx/T").join(name))
        }

        fn open(&self, arguments: &[String]) -> bool {
            self.opened.borrow_mut().push(arguments.to_vec());
            !self.open_fails
        }
    }

    pub fn press(target: FixTarget, terminal: Option<TerminalApp>) -> FixHandoff {
        let planned = handoff(target.host, target.open_in);
        FixHandoff {
            target,
            folder: planned.folder,
            title: planned.title,
            file: planned.file,
            package: planned.package,
            problem: planned.problem,
            terminal,
        }
    }

    pub fn every_target() -> Vec<FixTarget> {
        detect(&everything(TerminalApp::Iterm)).targets()
    }
}

#[test]
fn a_press_starts_what_its_plan_says_through_the_launcher() {
    use launching::{FakeLauncher, press};
    let claude_terminal = FixTarget {
        host: AgentHost::ClaudeCode,
        open_in: OpenIn::Terminal,
    };
    // iTerm: the .command file written, then opened with iTerm.
    let mac = everything(TerminalApp::Iterm);
    let launcher = FakeLauncher::default();
    let handed = press(claude_terminal, None);
    assert_eq!(
        hand_off(&mac, &launcher, &handed),
        FixOutcome::Started {
            terminal: TerminalApp::Iterm
        }
    );
    let name = "overcoil-fix-run_01j8x6a0b2c4d6e8f0g2h4j6k8.command";
    assert_eq!(command_file_name(&handed.package), name);
    let planned = handoff(AgentHost::ClaudeCode, OpenIn::Terminal);
    let command = shell_command(
        AgentHost::ClaudeCode,
        Path::new(CLAUDE),
        &planned.folder,
        &planned.prompt(),
    );
    assert_eq!(
        launcher.written.borrow().clone(),
        [(name.to_owned(), command_file(&command))]
    );
    assert_eq!(
        launcher.opened.borrow().clone(),
        [vec![
            "-a".to_owned(),
            ITERM.to_owned(),
            format!("/private/var/folders/xx/T/{name}")
        ]]
    );

    // The terminal the settings file names wins over the default: kitty through open -na.
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off(
            &mac,
            &launcher,
            &press(claude_terminal, Some(TerminalApp::Kitty))
        ),
        FixOutcome::Started {
            terminal: TerminalApp::Kitty
        }
    );
    assert!(launcher.written.borrow().is_empty());
    assert_eq!(
        launcher.opened.borrow()[0][..2],
        ["-na".to_owned(), KITTY.to_owned()]
    );

    // A desktop app: the link alone.
    let launcher = FakeLauncher::default();
    let claude_app = FixTarget {
        host: AgentHost::ClaudeCode,
        open_in: OpenIn::App,
    };
    assert_eq!(
        hand_off(&mac, &launcher, &press(claude_app, None)),
        FixOutcome::Opened
    );
    let opened = launcher.opened.borrow().clone();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].len(), 1);
    assert!(opened[0][0].starts_with("claude://code/new?q="));

    // Warp: opened, and its command handed back for the core to copy.
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off(
            &mac,
            &launcher,
            &press(claude_terminal, Some(TerminalApp::Warp))
        ),
        FixOutcome::Paste { command }
    );
    assert_eq!(
        launcher.opened.borrow().clone(),
        [vec!["-a".to_owned(), WARP.to_owned()]]
    );
}

#[test]
fn a_press_that_cant_start_falls_back_and_says_why() {
    use launching::{FakeLauncher, every_target, press};
    let target = |host, open_in| FixTarget { host, open_in };
    let mac = everything(TerminalApp::Iterm);
    let fallback = |reason| FixOutcome::Fallback { reason };

    // Not on this Mac: nothing is written or opened.
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off(
            &FakeMac::default(),
            &launcher,
            &press(target(AgentHost::Codex, OpenIn::App), None)
        ),
        fallback(FixFallback::NotFound)
    );
    assert!(launcher.opened.borrow().is_empty() && launcher.written.borrow().is_empty());

    let mut broken = press(target(AgentHost::Codex, OpenIn::Terminal), None);
    broken.folder.push('\n');
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off(&mac, &launcher, &broken),
        fallback(FixFallback::ControlCharacter)
    );
    assert!(launcher.opened.borrow().is_empty());

    let mut long = press(target(AgentHost::Codex, OpenIn::App), None);
    long.folder.push_str(&"a".repeat(LINK_MAX_BYTES));
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off(&mac, &launcher, &long),
        fallback(FixFallback::LinkTooLong)
    );
    assert!(launcher.opened.borrow().is_empty());

    // A file that can't be written, or an open that fails, opened nothing.
    let launcher = FakeLauncher {
        write_fails: true,
        ..FakeLauncher::default()
    };
    assert_eq!(
        hand_off(
            &mac,
            &launcher,
            &press(target(AgentHost::ClaudeCode, OpenIn::Terminal), None)
        ),
        fallback(FixFallback::NotOpened)
    );
    assert!(launcher.opened.borrow().is_empty());
    for target in every_target() {
        let launcher = FakeLauncher {
            open_fails: true,
            ..FakeLauncher::default()
        };
        assert_eq!(
            hand_off(&mac, &launcher, &press(target, None)),
            fallback(FixFallback::NotOpened),
            "{target:?}"
        );
    }
}

#[test]
fn the_command_file_is_owner_only_and_replaces_what_was_there_without_following_it() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = Scratch::new();
    let launcher = SystemLauncher {
        folder: scratch.0.clone(),
        ..SystemLauncher::new()
    };
    let path = launcher
        .write_command_file("overcoil-fix-run_a.command", "#!/bin/zsh -l\nfirst\n")
        .unwrap();
    assert_eq!(path, scratch.0.join("overcoil-fix-run_a.command"));
    let meta = fs::symlink_metadata(&path).unwrap();
    assert!(meta.file_type().is_file());
    assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    launcher
        .write_command_file("overcoil-fix-run_a.command", "second\n")
        .unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "second\n");

    // A link at the name is replaced, and what it named is left as it was.
    let elsewhere = scratch.0.join("elsewhere");
    fs::write(&elsewhere, "theirs").unwrap();
    fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &path).unwrap();
    launcher
        .write_command_file("overcoil-fix-run_a.command", "third\n")
        .unwrap();
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "theirs");
    assert!(fs::symlink_metadata(&path).unwrap().file_type().is_file());
    assert_eq!(fs::read_to_string(&path).unwrap(), "third\n");

    // A package path whose name isn't a run ID's never names the file.
    assert_eq!(
        command_file_name("/x/../../etc/passwd"),
        "overcoil-fix-passwd.command"
    );
    assert_eq!(command_file_name("/x/a b.json"), "overcoil-fix-run.command");
}

/// A press on the settings file's problems is planned as a run's is: each target opens in the
/// settings file's folder with the settings prompt and nothing else, a terminal's through its
/// own `.command` file, and a member holding a control character is never passed.
#[test]
fn a_settings_press_opens_the_agent_in_the_settings_folder_with_its_prompt() {
    use launching::FakeLauncher;
    const FOLDER: &str = "/Users/someone/Overcoil";
    const FILE: &str = "/Users/someone/Overcoil/overcoil.yaml";
    let lines = vec![SettingsFixLine {
        member: Some("clients.codex.capabilities".to_owned()),
        line: Some(745),
        reason: "needs_the_app".to_owned(),
        sentence: "Only the app can let Codex run commands without asking.".to_owned(),
    }];
    let handoff = |target: FixTarget| SettingsFixHandoff {
        target,
        folder: FOLDER.to_owned(),
        file: FILE.to_owned(),
        lines: lines.clone(),
        terminal: None,
    };
    let prompt = strings::settings_fix_prompt(FILE, &lines);
    let mac = everything(TerminalApp::Iterm);
    let detected = detect(&mac);
    for target in detected.targets() {
        let planned = plan_settings(&mac, &detected, AgentTerminal::Default, &handoff(target));
        let program = match target.host {
            AgentHost::ClaudeCode => Path::new(CLAUDE),
            AgentHost::Codex => Path::new(CODEX),
        };
        match (target.open_in, planned) {
            (OpenIn::App, Ok(Launch::Link { link })) => {
                assert_eq!(link, desktop_link(target.host, &prompt, FOLDER));
            }
            (OpenIn::Terminal, Ok(Launch::CommandFile { text, .. })) => assert_eq!(
                text,
                command_file(&shell_command(target.host, program, FOLDER, &prompt))
            ),
            (_, other) => panic!("{target:?} planned {other:?}"),
        }
    }

    let claude = FixTarget {
        host: AgentHost::ClaudeCode,
        open_in: OpenIn::Terminal,
    };
    let launcher = FakeLauncher::default();
    assert_eq!(
        hand_off_settings(&mac, &launcher, &handoff(claude)),
        FixOutcome::Started {
            terminal: TerminalApp::Iterm
        }
    );
    let written = launcher.written.borrow().clone();
    assert_eq!(written.len(), 1);
    assert_eq!(written[0].0, SETTINGS_COMMAND_FILE);

    let mut broken = handoff(claude);
    broken.lines[0].member = Some("clients.co\ndex.capabilities".to_owned());
    assert_eq!(
        plan_settings(&mac, &detected, AgentTerminal::Default, &broken),
        Err(Fallback::ControlCharacter)
    );
    let mut broken = handoff(claude);
    broken.folder.push('\u{7}');
    assert_eq!(
        hand_off_settings(&mac, &FakeLauncher::default(), &broken),
        FixOutcome::Fallback {
            reason: FixFallback::ControlCharacter
        }
    );
}
