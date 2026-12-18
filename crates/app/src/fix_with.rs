//! Fix with (`spec/policy/fix-handoff.md`): which hand-off targets this Mac offers, and what a
//! press on one starts.
//!
//! Detection reads, at each use and never cached, through [`FixPlatform`]: the `claude` and
//! `codex` programs on the `PATH` the person's interactive login shell sets, as a terminal's
//! shell sets it, with the Codex app's bundled program as the fallback for Codex; the person's default terminal, the application Launch
//! Services opens a `.command` file with; and the applications macOS lists for the `claude` and
//! `codex` link schemes. Tests replace the platform with a fake.
//!
//! A press is planned by [`plan`] from a [`Handoff`], which holds only the target, the
//! command's folder, its title, its file's path and the repair package file's path: the plan
//! has nothing of the run to put anywhere. The fix prompt names the package file, the title and
//! the command file; a terminal target runs the agent's program by its absolute path with that
//! prompt and, for Codex, `-C` and the folder, and nothing else, so no permission mode, flag,
//! configuration or credential is ever passed. Every path a shell receives is quoted as one
//! word, a path holding a control character is never passed, and a link longer than
//! [`LINK_MAX_BYTES`] is never opened.
//!
//! The login shell, the version probe and `/usr/bin/open` start through [`crate::programs`], with
//! their responsibility disclaimed: the shell runs the person's startup files and the programs
//! they name, which any process of the person's can change, so none of it may reach Overcoil's
//! Full Disk Access.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use overcoil_protocol::ops::AgentTerminal;

use crate::core::{
    AgentHost, FixFallback, FixHandoff, FixOutcome, FixTarget, OpenIn, SettingsFixHandoff,
    TerminalApp, strings,
};
use crate::programs::{self, Errors, Input, Program, Starter};

/// The longest link a desktop target is opened with, percent-encoded, in bytes; a longer one
/// would cut what it carries (`spec/policy/fix-handoff.md`, what is handed over).
pub const LINK_MAX_BYTES: usize = 2_048;

/// How long the login shell has to print its `PATH`, after which no program is found.
pub const LOGIN_PATH_BOUND: Duration = Duration::from_secs(5);

/// The content type of a `.command` file, whose default handler is the person's terminal.
pub const COMMAND_FILE_TYPE: &str = "com.apple.terminal.shell-script";

/// The shell script type, asked when the `.command` type has no handler.
pub const SHELL_SCRIPT_TYPE: &str = "public.shell-script";

/// The Codex app's bundle identifier.
pub const CODEX_APP: &str = "com.openai.codex";

/// Where the Codex app keeps its own `codex` program inside its bundle, in the order they are
/// tried: the launcher of the app's command-line package, then the program earlier releases
/// kept beside the app's resources. The locations are undocumented, so a program is used only
/// when it answers its version.
pub const CODEX_BUNDLED_PROGRAMS: [&str; 2] = [
    "Contents/Resources/codex-cli/bin/codex",
    "Contents/Resources/codex",
];

/// Terminal, where macOS installs it, for a Launch Services that doesn't name it.
pub const SYSTEM_TERMINAL: &str = "/System/Applications/Utilities/Terminal.app";

/// The shell a terminal that takes a command runs it with, as a login shell.
pub const ZSH: &str = "/bin/zsh";

/// The program a press opens a terminal, a `.command` file or a link with.
pub const OPEN: &str = "/usr/bin/open";

/// The command the login shell runs to print its `PATH`.
pub const PRINT_PATH: &str = "/usr/bin/printenv PATH";

/// What this Mac offers, each read when asked.
pub trait FixPlatform {
    /// The `PATH` the person's login shell sets, or none when it isn't printed within
    /// [`LOGIN_PATH_BOUND`].
    fn login_path(&self) -> Option<String>;
    /// Whether `path`, its links followed, is a regular file with an execute bit.
    fn is_executable(&self, path: &Path) -> bool;
    /// The bundle identifier of the application Launch Services opens `content_type` with.
    fn default_handler(&self, content_type: &str) -> Option<String>;
    /// Where the application with `bundle_identifier` is installed.
    fn application(&self, bundle_identifier: &str) -> Option<PathBuf>;
    /// Whether macOS lists an application for links of `scheme`.
    fn handles_scheme(&self, scheme: &str) -> bool;
    /// Whether `program --version` exits successfully within [`LOGIN_PATH_BOUND`].
    fn answers_version(&self, program: &Path) -> bool;
}

/// The terminal a bundle identifier names, from `fix-handoff.md`'s table.
pub fn terminal_of(bundle_identifier: &str) -> Option<TerminalApp> {
    TerminalApp::ALL
        .into_iter()
        .find(|terminal| bundle_identifier_of(*terminal) == bundle_identifier)
}

/// A terminal's bundle identifier.
pub fn bundle_identifier_of(terminal: TerminalApp) -> &'static str {
    match terminal {
        TerminalApp::Terminal => "com.apple.Terminal",
        TerminalApp::Iterm => "com.googlecode.iterm2",
        TerminalApp::Ghostty => "com.mitchellh.ghostty",
        TerminalApp::Kitty => "net.kovidgoyal.kitty",
        TerminalApp::Warp => "dev.warp.Warp-Stable",
    }
}

/// The link scheme an agent's desktop app takes.
pub fn scheme_of(host: AgentHost) -> &'static str {
    match host {
        AgentHost::ClaudeCode => "claude",
        AgentHost::Codex => "codex",
    }
}

/// What detection found on this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Detected {
    /// The `claude` program on the login shell's `PATH`.
    pub claude: Option<PathBuf>,
    /// The `codex` program on the login shell's `PATH`, or else the Codex app's own.
    pub codex: Option<PathBuf>,
    /// The person's default terminal, when it is one `fix-handoff.md` names.
    pub terminal: Option<TerminalApp>,
    /// Whether macOS lists an application for `claude` links.
    pub claude_app: bool,
    /// Whether macOS lists an application for `codex` links.
    pub codex_app: bool,
}

impl Detected {
    /// The program a terminal target of `host` starts.
    pub fn program(&self, host: AgentHost) -> Option<&Path> {
        match host {
            AgentHost::ClaudeCode => self.claude.as_deref(),
            AgentHost::Codex => self.codex.as_deref(),
        }
    }

    fn app(&self, host: AgentHost) -> bool {
        match host {
            AgentHost::ClaudeCode => self.claude_app,
            AgentHost::Codex => self.codex_app,
        }
    }

    /// Whether `target` is found.
    pub fn offers(&self, target: FixTarget) -> bool {
        match target.open_in {
            OpenIn::Terminal => self.program(target.host).is_some(),
            OpenIn::App => self.app(target.host),
        }
    }

    /// Every target found: the terminal targets, then the apps, Claude Code before Codex.
    pub fn targets(&self) -> Vec<FixTarget> {
        [OpenIn::Terminal, OpenIn::App]
            .into_iter()
            .flat_map(|open_in| {
                AgentHost::ALL
                    .into_iter()
                    .map(move |host| FixTarget { host, open_in })
            })
            .filter(|target| self.offers(*target))
            .collect()
    }
}

/// Reads what this Mac offers now.
pub fn detect(platform: &dyn FixPlatform) -> Detected {
    let path = platform.login_path().unwrap_or_default();
    let claude = on_path(platform, &path, "claude");
    let codex = on_path(platform, &path, "codex").or_else(|| {
        let app = platform.application(CODEX_APP)?;
        CODEX_BUNDLED_PROGRAMS
            .into_iter()
            .map(|program| app.join(program))
            .find(|program| platform.is_executable(program) && platform.answers_version(program))
    });
    Detected {
        claude,
        codex,
        terminal: default_terminal(platform),
        claude_app: platform.handles_scheme(scheme_of(AgentHost::ClaudeCode)),
        codex_app: platform.handles_scheme(scheme_of(AgentHost::Codex)),
    }
}

/// The first executable regular file named `name` in an absolute directory of `path`.
fn on_path(platform: &dyn FixPlatform, path: &str, name: &str) -> Option<PathBuf> {
    path.split(':')
        .filter(|directory| directory.starts_with('/'))
        .map(|directory| Path::new(directory).join(name))
        .find(|candidate| platform.is_executable(candidate))
}

/// The person's default terminal: the handler of a `.command` file, or else of a shell script,
/// when it is one of the terminals `fix-handoff.md` names.
pub fn default_terminal(platform: &dyn FixPlatform) -> Option<TerminalApp> {
    platform
        .default_handler(COMMAND_FILE_TYPE)
        .or_else(|| platform.default_handler(SHELL_SCRIPT_TYPE))
        .as_deref()
        .and_then(terminal_of)
}

/// The terminal a terminal target opens and where it is installed: the one the settings file
/// names while it is installed, otherwise the detected default while it is installed, otherwise
/// Terminal.
pub fn terminal_to_open(
    platform: &dyn FixPlatform,
    setting: AgentTerminal,
    detected: Option<TerminalApp>,
) -> (TerminalApp, PathBuf) {
    let named = match setting {
        AgentTerminal::Default => detected,
        AgentTerminal::Terminal => Some(TerminalApp::Terminal),
        AgentTerminal::Iterm => Some(TerminalApp::Iterm),
        AgentTerminal::Ghostty => Some(TerminalApp::Ghostty),
        AgentTerminal::Kitty => Some(TerminalApp::Kitty),
        AgentTerminal::Warp => Some(TerminalApp::Warp),
    };
    named
        .and_then(|terminal| {
            platform
                .application(bundle_identifier_of(terminal))
                .map(|app| (terminal, app))
        })
        .unwrap_or_else(|| {
            (
                TerminalApp::Terminal,
                platform
                    .application(bundle_identifier_of(TerminalApp::Terminal))
                    .unwrap_or_else(|| PathBuf::from(SYSTEM_TERMINAL)),
            )
        })
}

/// What a press hands over: the target, four facts about the command and its package, and the
/// ID of the run's problem when it has one, and nothing of the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    pub target: FixTarget,
    /// The command's folder, absolute.
    pub folder: String,
    /// The command's title.
    pub title: String,
    /// The command file's absolute path.
    pub file: String,
    /// The repair package file's absolute path, as `decision.write_repair_file` answered it.
    pub package: String,
    /// The run's problem in the problem log, which the prompt names with the command line that
    /// reads it; none when the run has none.
    pub problem: Option<String>,
}

impl Handoff {
    /// The fix prompt.
    pub fn prompt(&self) -> String {
        strings::fix_prompt(
            &self.package,
            &self.title,
            &self.file,
            self.problem.as_deref(),
        )
    }
}

/// What a press starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// A `.command` file holding `text`, written to the app's temporary folder and opened with
    /// the terminal at `app`: Terminal and iTerm.
    CommandFile { app: PathBuf, text: String },
    /// `/usr/bin/open` with `arguments`: Ghostty and kitty, a new instance with the command
    /// after `--args`.
    Open { arguments: Vec<String> },
    /// The link, opened with the application macOS lists for its scheme; it fills in a new
    /// session and waits for the person's Send.
    Link { link: String },
    /// `command` copied, then the terminal at `app` opened, for the person to paste: Warp, which
    /// can't be told to run a command.
    CopyAndOpen { app: PathBuf, command: String },
}

/// Why a press falls back to "Copy fix prompt".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// The target isn't found on this Mac.
    NotFound,
    /// A path holds a control character.
    ControlCharacter,
    /// The link would be longer than [`LINK_MAX_BYTES`].
    LinkTooLong,
}

/// Plans a press: what it starts, or why it falls back to copying the prompt.
pub fn plan(
    platform: &dyn FixPlatform,
    detected: &Detected,
    setting: AgentTerminal,
    handoff: &Handoff,
) -> Result<Launch, Fallback> {
    plan_prompt(
        platform,
        detected,
        setting,
        handoff.target,
        &handoff.folder,
        &handoff.prompt(),
        &[&handoff.folder, &handoff.file, &handoff.package],
    )
}

/// Plans a press on the settings file's problems, as a run's is planned: the agent opens in
/// the settings file's folder with the settings prompt, which names the file's path and each
/// problem and nothing the file holds.
pub fn plan_settings(
    platform: &dyn FixPlatform,
    detected: &Detected,
    setting: AgentTerminal,
    handoff: &SettingsFixHandoff,
) -> Result<Launch, Fallback> {
    let prompt = strings::settings_fix_prompt(&handoff.file, &handoff.lines);
    plan_prompt(
        platform,
        detected,
        setting,
        handoff.target,
        &handoff.folder,
        &prompt,
        &[&handoff.folder, &handoff.file, &prompt],
    )
}

/// Plans what starts `target` in `folder` with `prompt`, or why it falls back: `checked`, the
/// paths and texts that would reach a shell or a link, must hold no control character.
fn plan_prompt(
    platform: &dyn FixPlatform,
    detected: &Detected,
    setting: AgentTerminal,
    target: FixTarget,
    folder: &str,
    prompt: &str,
    checked: &[&String],
) -> Result<Launch, Fallback> {
    if checked
        .iter()
        .any(|text| text.chars().any(char::is_control))
    {
        return Err(Fallback::ControlCharacter);
    }
    let host = target.host;
    match target.open_in {
        OpenIn::App => {
            if !detected.offers(target) {
                return Err(Fallback::NotFound);
            }
            let link = desktop_link(host, prompt, folder);
            if link.len() > LINK_MAX_BYTES {
                return Err(Fallback::LinkTooLong);
            }
            Ok(Launch::Link { link })
        }
        OpenIn::Terminal => {
            let program = detected.program(host).ok_or(Fallback::NotFound)?;
            let command = shell_command(host, program, folder, prompt);
            let (terminal, app) = terminal_to_open(platform, setting, detected.terminal);
            Ok(match terminal {
                TerminalApp::Terminal | TerminalApp::Iterm => Launch::CommandFile {
                    app,
                    text: command_file(&command),
                },
                TerminalApp::Ghostty => Launch::Open {
                    arguments: open_new(&app, &["-e"], &command),
                },
                TerminalApp::Kitty => Launch::Open {
                    arguments: open_new(&app, &[], &command),
                },
                TerminalApp::Warp => Launch::CopyAndOpen { app, command },
            })
        }
    }
}

/// The words a terminal target's program is started with: Claude Code with the prompt, Codex
/// with `-C`, the folder and the prompt. Nothing else is ever passed.
pub fn agent_words(host: AgentHost, program: &Path, folder: &str, prompt: &str) -> Vec<String> {
    let program = program.to_string_lossy().into_owned();
    match host {
        AgentHost::ClaudeCode => vec![program, prompt.to_owned()],
        AgentHost::Codex => vec![
            program,
            "-C".to_owned(),
            folder.to_owned(),
            prompt.to_owned(),
        ],
    }
}

/// The shell command a terminal runs: into the command's folder, then the agent in its place.
pub fn shell_command(host: AgentHost, program: &Path, folder: &str, prompt: &str) -> String {
    let words: Vec<String> = agent_words(host, program, folder, prompt)
        .iter()
        .map(|word| shell_word(word))
        .collect();
    format!("cd -- {} && exec {}", shell_word(folder), words.join(" "))
}

/// A `.command` file that removes itself as it starts, then runs `command` in a login shell.
pub fn command_file(command: &str) -> String {
    format!("#!{ZSH} -l\nrm -f -- \"$0\"\n{command}\n")
}

/// `open -na <app> --args [<before>...] /bin/zsh -lc <command>`, without `open` itself.
fn open_new(app: &Path, before: &[&str], command: &str) -> Vec<String> {
    let mut arguments = vec![
        "-na".to_owned(),
        app.to_string_lossy().into_owned(),
        "--args".to_owned(),
    ];
    arguments.extend(before.iter().map(|word| (*word).to_owned()));
    arguments.extend([ZSH.to_owned(), "-lc".to_owned(), command.to_owned()]);
    arguments
}

/// `text` as one single-quoted shell word.
pub fn shell_word(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// A desktop app's link: `claude://code/new` with `q` and `folder`, or `codex://new` with
/// `prompt` and `path`, each value percent-encoded.
pub fn desktop_link(host: AgentHost, prompt: &str, folder: &str) -> String {
    match host {
        AgentHost::ClaudeCode => format!(
            "claude://code/new?q={}&folder={}",
            percent_encode(prompt),
            percent_encode(folder)
        ),
        AgentHost::Codex => format!(
            "codex://new?prompt={}&path={}",
            percent_encode(prompt),
            percent_encode(folder)
        ),
    }
}

/// Every byte but the unreserved characters of RFC 3986 as `%XX`.
fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// What starts a planned press: the `.command` file written and `/usr/bin/open` run. Tests
/// replace it with a fake that records what it is asked to do and starts nothing.
pub trait FixLauncher {
    /// Writes `text` as a `.command` file named `name` in the app's own temporary folder, mode
    /// `0700`, replacing one of that name and never following a link, and answers its path.
    fn write_command_file(&self, name: &str, text: &str) -> std::io::Result<PathBuf>;
    /// Runs `/usr/bin/open` with `arguments`, answering whether it succeeded.
    fn open(&self, arguments: &[String]) -> bool;
}

/// The settings file's terminal from the hand-off's: none is `default`.
fn setting_of(terminal: Option<TerminalApp>) -> AgentTerminal {
    match terminal {
        None => AgentTerminal::Default,
        Some(TerminalApp::Terminal) => AgentTerminal::Terminal,
        Some(TerminalApp::Iterm) => AgentTerminal::Iterm,
        Some(TerminalApp::Ghostty) => AgentTerminal::Ghostty,
        Some(TerminalApp::Kitty) => AgentTerminal::Kitty,
        Some(TerminalApp::Warp) => AgentTerminal::Warp,
    }
}

/// Performs a press: finds the targets again, plans the launch and starts it, and answers what
/// it started. Nothing here reads, copies or touches the pasteboard: a [`FixOutcome::Paste`] or
/// [`FixOutcome::Fallback`] leaves the copying to the core.
pub fn hand_off(
    platform: &dyn FixPlatform,
    launcher: &dyn FixLauncher,
    handoff: &FixHandoff,
) -> FixOutcome {
    let detected = detect(platform);
    let setting = setting_of(handoff.terminal);
    let planned = Handoff {
        target: handoff.target,
        folder: handoff.folder.clone(),
        title: handoff.title.clone(),
        file: handoff.file.clone(),
        package: handoff.package.clone(),
        problem: handoff.problem.clone(),
    };
    let launch = plan(platform, &detected, setting, &planned);
    start(
        platform,
        launcher,
        &detected,
        setting,
        launch,
        &command_file_name(&planned.package),
    )
}

/// Performs a press on the settings file's problems, as [`hand_off`] performs a run's.
pub fn hand_off_settings(
    platform: &dyn FixPlatform,
    launcher: &dyn FixLauncher,
    handoff: &SettingsFixHandoff,
) -> FixOutcome {
    let detected = detect(platform);
    let setting = setting_of(handoff.terminal);
    let launch = plan_settings(platform, &detected, setting, handoff);
    start(
        platform,
        launcher,
        &detected,
        setting,
        launch,
        SETTINGS_COMMAND_FILE,
    )
}

/// The `.command` file a press on the settings file's problems writes, which a later one
/// replaces.
pub const SETTINGS_COMMAND_FILE: &str = "overcoil-fix-settings.command";

/// Starts a planned launch, writing a `.command` file named `file_name` for Terminal and iTerm,
/// and answers what it started.
fn start(
    platform: &dyn FixPlatform,
    launcher: &dyn FixLauncher,
    detected: &Detected,
    setting: AgentTerminal,
    launch: Result<Launch, Fallback>,
    file_name: &str,
) -> FixOutcome {
    let fallback = |reason| FixOutcome::Fallback { reason };
    let launch = match launch {
        Ok(launch) => launch,
        Err(Fallback::NotFound) => return fallback(FixFallback::NotFound),
        Err(Fallback::ControlCharacter) => return fallback(FixFallback::ControlCharacter),
        Err(Fallback::LinkTooLong) => return fallback(FixFallback::LinkTooLong),
    };
    let app_word = |app: &Path| app.to_string_lossy().into_owned();
    match launch {
        Launch::CommandFile { app, text } => {
            let terminal = terminal_to_open(platform, setting, detected.terminal).0;
            let Ok(file) = launcher.write_command_file(file_name, &text) else {
                return fallback(FixFallback::NotOpened);
            };
            let arguments = vec![
                "-a".to_owned(),
                app_word(&app),
                file.to_string_lossy().into_owned(),
            ];
            if launcher.open(&arguments) {
                FixOutcome::Started { terminal }
            } else {
                fallback(FixFallback::NotOpened)
            }
        }
        Launch::Open { arguments } => {
            let terminal = terminal_to_open(platform, setting, detected.terminal).0;
            if launcher.open(&arguments) {
                FixOutcome::Started { terminal }
            } else {
                fallback(FixFallback::NotOpened)
            }
        }
        Launch::Link { link } => {
            if launcher.open(&[link]) {
                FixOutcome::Opened
            } else {
                fallback(FixFallback::NotOpened)
            }
        }
        Launch::CopyAndOpen { app, command } => {
            if launcher.open(&["-a".to_owned(), app_word(&app)]) {
                FixOutcome::Paste { command }
            } else {
                fallback(FixFallback::NotOpened)
            }
        }
    }
}

/// The `.command` file's name: `overcoil-fix-` and the package file's name without `.json`, so
/// each run has one and a later press for it replaces it.
pub fn command_file_name(package: &str) -> String {
    let stem = Path::new(package)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or_else(|| "run".to_owned());
    format!("overcoil-fix-{stem}.command")
}

/// The app's own temporary folder and `/usr/bin/open`, started disclaimed.
pub struct SystemLauncher {
    /// The folder `.command` files are written in: the process's per-user temporary folder.
    pub folder: PathBuf,
    /// `/usr/bin/open`, or a stand-in that takes its arguments.
    pub open: PathBuf,
    /// What starts `open`.
    pub starter: Arc<dyn Starter>,
}

impl SystemLauncher {
    pub fn new() -> Self {
        Self {
            folder: std::env::temp_dir(),
            open: PathBuf::from(OPEN),
            starter: programs::Disclaimed::shared(),
        }
    }
}

impl Default for SystemLauncher {
    fn default() -> Self {
        Self::new()
    }
}

impl FixLauncher for SystemLauncher {
    fn write_command_file(&self, name: &str, text: &str) -> std::io::Result<PathBuf> {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let path = self.folder.join(name);
        match std::fs::symlink_metadata(&path) {
            Ok(_) => std::fs::remove_file(&path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        // Creating it new refuses whatever is there, a link included, so nothing is followed.
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o700)
            .open(&path)?;
        file.set_permissions(std::fs::Permissions::from_mode(0o700))?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        Ok(path)
    }

    fn open(&self, arguments: &[String]) -> bool {
        programs::status(&*self.starter, &open_program(&self.open, arguments))
            .is_ok_and(|status| status.success())
    }
}

/// `open`, `/usr/bin/open` but in a test, with `arguments`, in the app's own environment and
/// working directory, with nothing on its standard input and its standard error discarded.
pub fn open_program(open: &Path, arguments: &[String]) -> Program {
    Program {
        executable: open.to_path_buf(),
        args: arguments.to_vec(),
        cwd: programs::working_directory(),
        env: programs::inherited(),
        input: Input::Null,
        errors: Errors::Discarded,
    }
}

/// This Mac: the login shell from the user database, the file system, and Launch Services
/// through the macOS adapter.
pub struct System {
    /// The login shell, from the user database.
    pub shell: Option<PathBuf>,
    /// What starts the login shell and the version probe.
    pub starter: Arc<dyn Starter>,
}

impl System {
    pub fn new() -> Self {
        #[cfg(target_os = "macos")]
        let shell = overcoil_platform_macos::process::login_shell().ok();
        #[cfg(not(target_os = "macos"))]
        let shell = None;
        Self {
            shell,
            starter: programs::Disclaimed::shared(),
        }
    }
}

impl Default for System {
    fn default() -> Self {
        Self::new()
    }
}

/// The login shell started as `-i -l -c` and the command that prints its `PATH`, in the app's
/// own environment and working directory, with nothing on its standard input and its standard
/// error discarded. A terminal starts an interactive login shell, and the line that adds the
/// agents' folder to `PATH` often sits in a file only an interactive shell reads (zsh's
/// `~/.zshrc`), so a shell started without `-i` misses the programs a terminal finds.
pub fn login_path_program(shell: &Path) -> Program {
    Program {
        executable: shell.to_path_buf(),
        args: vec![
            "-i".to_owned(),
            "-l".to_owned(),
            "-c".to_owned(),
            PRINT_PATH.to_owned(),
        ],
        cwd: programs::working_directory(),
        env: programs::inherited(),
        input: Input::Null,
        errors: Errors::Discarded,
    }
}

/// `program --version`, started as the login shell is.
pub fn version_program(program: &Path) -> Program {
    Program {
        executable: program.to_path_buf(),
        args: vec!["--version".to_owned()],
        cwd: programs::working_directory(),
        env: programs::inherited(),
        input: Input::Null,
        errors: Errors::Discarded,
    }
}

impl FixPlatform for System {
    fn login_path(&self) -> Option<String> {
        let shell = self.shell.as_ref()?;
        let output = bounded_output(&*self.starter, &login_path_program(shell), LOGIN_PATH_BOUND)?;
        // Startup files may print before the command does; its line is the last one.
        output
            .lines()
            .last()
            .map(str::to_owned)
            .filter(|path| !path.is_empty())
    }

    fn is_executable(&self, path: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
    }

    fn default_handler(&self, content_type: &str) -> Option<String> {
        #[cfg(target_os = "macos")]
        return overcoil_platform_macos::handlers::default_handler(content_type);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = content_type;
            None
        }
    }

    fn application(&self, bundle_identifier: &str) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        return overcoil_platform_macos::handlers::application(bundle_identifier);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = bundle_identifier;
            None
        }
    }

    fn handles_scheme(&self, scheme: &str) -> bool {
        #[cfg(target_os = "macos")]
        return overcoil_platform_macos::handlers::handles_scheme(scheme);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = scheme;
            false
        }
    }

    fn answers_version(&self, program: &Path) -> bool {
        bounded_output(&*self.starter, &version_program(program), LOGIN_PATH_BOUND).is_some()
    }
}

/// Starts `program`, which leads a process group of its own so no terminal reaches it, and
/// answers its standard output when it exits successfully within `bound`; past the bound its
/// group is stopped and nothing is answered.
fn bounded_output(starter: &dyn Starter, program: &Program, bound: Duration) -> Option<String> {
    let mut started = starter.start(program).ok()?;
    let Some(mut stdout) = started.stdout.take() else {
        started.kill();
        let _ = started.wait();
        return None;
    };
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = sender.send(bytes);
    });
    let deadline = Instant::now() + bound;
    let status = loop {
        match started.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => break None,
        }
    };
    let Some(status) = status else {
        // The whole group, so a startup file's background job doesn't hold the pipe open.
        started.kill();
        let _ = started.wait();
        return None;
    };
    if !status.success() {
        return None;
    }
    // A process the shell left running may hold the output open; what it printed by the bound
    // is all that is read.
    let bytes = receiver
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .ok()?;
    String::from_utf8(bytes).ok()
}
