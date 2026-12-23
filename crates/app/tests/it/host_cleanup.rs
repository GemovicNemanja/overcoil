//! Adding and removing Overcoil's server in the agent hosts' configurations, against
//! `spec/storage/fixtures/host-cleanup.json` and the failures the fixtures leave to their tests.
//! Every edit runs over files in a disposable home, on macOS through the platform's own calls
//! and elsewhere through a stand-in for them.

use std::cell::RefCell;
use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_app::core::{AgentConfiguration, AgentHost};
use overcoil_app::hosts::removal::{
    Edited, Removal, RemovalFailure, installed_programs, remove, without_server,
};
use overcoil_app::hosts::{Exchange, backup_path, config_path, configure, removal_backup_path};
use overcoil_fixtures::{Case, Manifest};

const HOSTS: [AgentHost; 2] = [AgentHost::ClaudeCode, AgentHost::Codex];

/// Cases a step around the removal decides before it is reached: the settings page, the
/// revocation, a newer connection and the uninstall. No step calls the removal, so these are
/// read for what they expect of the file, and run once one does.
const DECIDED_BY_THE_CALLER: [&str; 6] = [
    "unapproved-settings",
    "decision-failed",
    "new-enrollment",
    "uninstall-refused",
    "second-copy",
    "app-already-gone",
];

type Action = Box<dyn FnOnce()>;

/// The platform's calls, with another program's save made just before an exchange.
#[derive(Default)]
pub struct Files {
    before_swap: RefCell<Vec<Option<Action>>>,
    no_swap: bool,
    no_access: bool,
}

impl Exchange for Files {
    fn swap(&self, a: &Path, b: &Path) -> io::Result<()> {
        if self.no_swap {
            return Err(io::Error::from(io::ErrorKind::Unsupported));
        }
        let action = self.before_swap.borrow_mut().pop().flatten();
        if let Some(action) = action {
            action();
        }
        #[cfg(target_os = "macos")]
        return overcoil_app::hosts::MacExchange.swap(a, b);
        #[cfg(not(target_os = "macos"))]
        {
            // What the Mac does in one step, in three.
            let aside = a.with_extension("aside");
            fs::rename(a, &aside)?;
            fs::rename(b, a)?;
            fs::rename(&aside, b)
        }
    }

    fn copy_access(&self, from: &Path, to: &Path) -> io::Result<()> {
        if self.no_access {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        #[cfg(target_os = "macos")]
        return overcoil_app::hosts::MacExchange.copy_access(from, to);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (from, to);
            Ok(())
        }
    }
}

/// One host in a login home of its own, removed when dropped.
struct Setup {
    host: AgentHost,
    home: PathBuf,
    files: Files,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// What a path holds: nothing, a folder, or a file's bytes and mode, through a link.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Held {
    Nothing,
    Folder,
    File(String, u32),
}

fn held(path: &Path) -> Held {
    match fs::metadata(path) {
        Err(_) => Held::Nothing,
        Ok(facts) if facts.is_dir() => Held::Folder,
        Ok(facts) => Held::File(fs::read_to_string(path).unwrap(), facts.mode() & 0o777),
    }
}

impl Setup {
    /// A home where the host's configuration is as its person wrote it, readable by others.
    fn new(host: AgentHost) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let home = std::env::temp_dir().join(format!(
            "overcoil-host-cleanup-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&home);
        let setup = Self {
            host,
            home,
            files: Files::default(),
        };
        fs::create_dir_all(setup.live().parent().unwrap()).unwrap();
        setup.write(match host {
            AgentHost::ClaudeCode => "{\"theme\": \"dark\"}\n",
            AgentHost::Codex => "model = \"x\" # mine\n",
        });
        set_mode(&setup.live(), 0o644);
        setup
    }

    /// [`Setup::new`] with the server connected.
    fn connected(host: AgentHost) -> Self {
        let setup = Self::new(host);
        setup.connect();
        setup
    }

    fn live(&self) -> PathBuf {
        config_path(&self.home, self.host)
    }

    fn original(&self) -> PathBuf {
        backup_path(&self.live())
    }

    fn latest(&self) -> PathBuf {
        removal_backup_path(&self.live())
    }

    fn text(&self) -> String {
        fs::read_to_string(self.live()).unwrap()
    }

    fn write(&self, text: &str) {
        fs::write(self.live(), text).unwrap();
    }

    fn edit(&self, from: &str, to: &str) {
        let text = self.text();
        assert!(text.contains(from), "{from}");
        self.write(&text.replace(from, to));
    }

    /// Connects with the program of the copy in the shared Applications folder, which Connect
    /// asks to be there: it is written as the stand-in in the home, and then as the shared one.
    fn connect(&self) {
        let tool = self.home.join("tool");
        fs::write(&tool, "").unwrap();
        let outcome = configure(&self.files, &self.home, self.host, &tool);
        let file = self.live().to_string_lossy().into_owned();
        assert_eq!(outcome, AgentConfiguration::Added { file });
        self.edit(tool.to_str().unwrap(), &self.program());
        fs::remove_file(tool).unwrap();
    }

    fn program(&self) -> String {
        "/Applications/Overcoil.app/Contents/Helpers/overcoil".to_owned()
    }

    fn remove(&self) -> Result<Removal, RemovalFailure> {
        remove(&self.files, &self.home, self.host)
    }

    /// `text` without the server Connect writes, worked out here from its words.
    fn without_entry(&self, text: &str) -> String {
        let program = self.program();
        let entry = match self.host {
            AgentHost::ClaudeCode => format!(
                "\"overcoil\": {{\"args\":[\"mcp\",\"--client\",\"claude-code\"],\"command\":\"{program}\",\"env\":{{}},\"type\":\"stdio\"}}"
            ),
            AgentHost::Codex => format!(
                "[mcp_servers.overcoil]\ncommand = \"{program}\"\nargs = [\"mcp\", \"--client\", \"codex\"]\n"
            ),
        };
        assert_eq!(text.matches(&entry).count(), 1, "{text}");
        text.replace(&entry, "")
    }

    /// What another program saves: the file with something of its own in it.
    fn saved(&self) -> String {
        let text = self.text();
        match self.host {
            AgentHost::ClaudeCode => text.replacen("dark", "light", 1),
            AgentHost::Codex => text.replacen("mine", "theirs", 1),
        }
    }

    /// Has another program save `text` just before the next exchange, by renaming a new file
    /// over the old or by writing into it.
    fn save_before_swap(&self, text: String, renames: bool) {
        let (live, aside) = (self.live(), self.home.join("another-program"));
        let save = move || {
            if renames {
                fs::write(&aside, text).unwrap();
                set_mode(&aside, 0o644);
                fs::rename(&aside, &live).unwrap();
            } else {
                fs::write(&live, text).unwrap();
            }
        };
        self.files
            .before_swap
            .borrow_mut()
            .push(Some(Box::new(save)));
    }

    /// Leaves an exchange undisturbed, before the saves queued so far.
    fn leave_a_swap(&self) {
        self.files.before_swap.borrow_mut().push(None);
    }

    fn link(&self) -> PathBuf {
        let real = self.home.join("dotfiles").join("real");
        fs::create_dir(real.parent().unwrap()).unwrap();
        fs::rename(self.live(), &real).unwrap();
        symlink(&real, self.live()).unwrap();
        real
    }

    fn stray_files(&self) -> Vec<String> {
        [self.live().parent().unwrap(), &self.home.join("dotfiles")]
            .into_iter()
            .filter_map(|folder| fs::read_dir(folder).ok())
            .flatten()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.contains("overcoil-write") || name.contains("aside"))
            .collect()
    }
}

fn prepare(setup: &Setup, event: &str) {
    match event {
        "already-present" => {
            let theirs = setup.text();
            let tool = setup.home.join("tool");
            fs::write(&tool, "").unwrap();
            assert!(matches!(
                configure(&setup.files, &setup.home, setup.host, &tool),
                AgentConfiguration::AlreadyPresent { .. }
            ));
            assert_eq!(setup.text(), theirs);
        }
        "change-client" => match setup.host {
            AgentHost::ClaudeCode => setup.edit("claude-code", "codex"),
            AgentHost::Codex => setup.edit("codex", "claude-code"),
        },
        "change-path" => setup.edit("/Applications/Overcoil.app", "/opt/overcoil"),
        "add-field" => match setup.host {
            AgentHost::ClaudeCode => setup.edit("\"env\":{}", "\"env\":{},\"timeout\":20"),
            AgentHost::Codex => setup.edit("command = ", "startup_timeout_sec = 20\ncommand = "),
        },
        "delete-file" => fs::remove_file(setup.live()).unwrap(),
        "link-file" => {
            setup.link();
        }
        "other-latest" => {
            fs::write(setup.latest(), "somebody's").unwrap();
            set_mode(&setup.latest(), 0o644);
        }
        "old-copies" => {
            fs::write(setup.original(), "an earlier first copy").unwrap();
            fs::write(setup.latest(), "an earlier removal's copy").unwrap();
        }
        "block-latest" => fs::create_dir(setup.latest()).unwrap(),
        "two-prior-cycles" => {
            for _ in 0..2 {
                assert_eq!(setup.remove(), Ok(Removal::Removed));
                setup.connect();
            }
        }
        "already-removed" => assert_eq!(setup.remove(), Ok(Removal::Removed)),
        "failed-copy-before" => {
            fs::create_dir(setup.latest()).unwrap();
            assert_eq!(setup.remove(), Err(RemovalFailure::Backup));
            fs::remove_dir(setup.latest()).unwrap();
        }
        "save-during-edit" => setup.save_before_swap(setup.saved(), true),
        // The connection behind the server doesn't matter to its removal.
        "cancel-after-insertion" => {}
        other => panic!("unknown event {other}"),
    }
}

fn run_case(case: &Case, host: AgentHost) {
    let name = format!("{} ({host:?})", case.name);
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();
    let connects = input["action"] == "connect";
    let setup = if connects {
        Setup::new(host)
    } else {
        Setup::connected(host)
    };
    let in_home = |text: &str| text.replace("{home}", setup.home.to_str().unwrap());
    if let Some(source) = input["source"].as_str() {
        setup.write(&in_home(source));
    }
    let saved = setup.saved();
    for event in input["events"].as_array().into_iter().flatten() {
        prepare(&setup, event.as_str().unwrap());
    }

    let was_link = setup.live().is_symlink();
    let (source, original, latest) = (
        held(&setup.live()),
        held(&setup.original()),
        held(&setup.latest()),
    );
    let answer = if connects {
        setup.connect();
        "added"
    } else {
        match setup.remove() {
            Ok(Removal::Removed) => "removed",
            Ok(Removal::Absent) => "absent",
            Ok(Removal::Different) => "different",
            Err(RemovalFailure::Unclear) => "unclear",
            Err(RemovalFailure::Backup) => "backup",
            Err(other) => panic!("{name}: {other:?}"),
        }
    };
    assert_eq!(answer, expected["outcome"], "{name}");

    let file = held(&setup.live());
    let text = |held: &Held| match held {
        Held::File(text, _) => text.clone(),
        other => panic!("{name}: {other:?}"),
    };
    match expected["file"].as_str().unwrap() {
        "unchanged" => assert_eq!(file, source, "{name}"),
        "absent" => assert_eq!(file, Held::Nothing, "{name}"),
        "without-entry" => {
            assert_eq!(text(&file), setup.without_entry(&text(&source)), "{name}");
        }
        "saved-without-entry" => {
            assert_eq!(text(&file), setup.without_entry(&saved), "{name}");
        }
        with @ ("with-entry" | "saved-with-entry") => {
            let before = if with == "with-entry" {
                text(&source)
            } else {
                saved.clone()
            };
            // Connect's own line breaks aside, what is around the server is what was there.
            let left = setup.without_entry(&text(&file));
            assert!(left.len() > before.len(), "{name}");
            let mut left = left.chars();
            assert!(before.chars().all(|c| left.any(|left| left == c)), "{name}");
        }
        literal => assert_eq!(text(&file), in_home(literal), "{name}"),
    }
    if let (Held::File(_, before), Held::File(_, after)) = (&source, &file) {
        assert_eq!(before, after, "{name}: permissions");
    }
    assert_eq!(setup.live().is_symlink(), was_link, "{name}: the link");
    match expected["latest"].as_str().unwrap() {
        "unchanged" => assert_eq!(held(&setup.latest()), latest, "{name}"),
        "source" => assert_eq!(
            held(&setup.latest()),
            Held::File(text(&source), 0o600),
            "{name}"
        ),
        "saved" => assert_eq!(
            held(&setup.latest()),
            Held::File(saved.clone(), 0o600),
            "{name}"
        ),
        other => panic!("{name}: {other}"),
    }
    if original != Held::Nothing || !connects {
        assert_eq!(held(&setup.original()), original, "{name}: the first copy");
    }
    if let Some(copies) = expected["backups"].as_u64() {
        let found = [setup.original(), setup.latest()]
            .iter()
            .filter(|path| path.is_file())
            .count();
        assert_eq!(found as u64, copies, "{name}");
    }
    assert_eq!(setup.stray_files(), Vec::<String>::new(), "{name}");
}

#[test]
fn every_fixture_case_ends_as_it_says() {
    let cases = Manifest::load("storage", "host-cleanup").unwrap().cases;
    for name in DECIDED_BY_THE_CALLER {
        assert!(cases.iter().any(|case| case.name == name), "{name}");
    }
    for case in &cases {
        let expected = case.expected().unwrap();
        let decided = DECIDED_BY_THE_CALLER.contains(&case.name.as_str());
        assert_eq!(
            decided,
            expected["outcome"] == "skipped" || expected["outcome"] == "manual",
            "{}",
            case.name
        );
        if decided {
            assert_eq!(expected["file"], "unchanged", "{}", case.name);
            assert_eq!(expected["latest"], "unchanged", "{}", case.name);
            continue;
        }
        let input = &case.input().unwrap()["json"];
        let named = match input["host"].as_str().unwrap() {
            "claude-code" => AgentHost::ClaudeCode,
            "codex" => AgentHost::Codex,
            other => panic!("{}: {other}", case.name),
        };
        run_case(case, named);
        // A case that supplies no bytes says the same of either host.
        if input["source"].is_null() {
            for host in HOSTS.into_iter().filter(|host| *host != named) {
                run_case(case, host);
            }
        }
    }
}

#[test]
fn a_save_just_before_the_exchange_is_never_lost() {
    for host in HOSTS {
        for renames in [true, false] {
            // The save took the server out: nothing is left to do.
            let setup = Setup::connected(host);
            let saved = setup.without_entry(&setup.text());
            setup.save_before_swap(saved.clone(), renames);
            assert_eq!(setup.remove(), Ok(Removal::Absent));
            assert_eq!(setup.text(), saved);

            // One that changed the server keeps its own.
            let setup = Setup::connected(host);
            let saved = setup.text().replace("--client", "--other");
            setup.save_before_swap(saved.clone(), renames);
            assert_eq!(setup.remove(), Ok(Removal::Different));
            assert_eq!(setup.text(), saved);

            // Saved again while the first save is put back: the latest is the live one.
            let setup = Setup::connected(host);
            let text = setup.text().replace("--client", "--other");
            for count in (0..3).rev() {
                setup.save_before_swap(format!("{text}{}", "\n".repeat(count)), renames);
            }
            assert_eq!(setup.remove(), Ok(Removal::Different));
            assert_eq!(setup.text(), format!("{text}\n\n"));
            assert_eq!(setup.stray_files(), Vec::<String>::new());

            // A program that saves every time wins every time.
            let setup = Setup::connected(host);
            let text = setup.text();
            for count in 0..5 {
                setup.leave_a_swap();
                setup.save_before_swap(format!("{text}{}", "\n".repeat(count + 1)), renames);
            }
            assert_eq!(setup.remove(), Err(RemovalFailure::Busy));
            assert_eq!(setup.text(), format!("{text}\n"));
            assert_eq!(setup.stray_files(), Vec::<String>::new());
        }
    }
}

#[test]
fn connect_goes_on_where_the_platform_cant_exchange_and_a_removal_doesnt() {
    for host in HOSTS {
        for no_access in [true, false] {
            let mut setup = Setup::new(host);
            setup.files.no_swap = !no_access;
            setup.files.no_access = no_access;
            set_mode(&setup.live(), 0o640);
            setup.connect();
            let connected = held(&setup.live());
            assert!(matches!(connected, Held::File(_, 0o640)));
            assert_eq!(setup.remove(), Err(RemovalFailure::File));
            assert_eq!(held(&setup.live()), connected);
            assert_eq!(setup.stray_files(), Vec::<String>::new());
        }
    }
}

#[test]
fn a_link_is_followed_and_replaced_only_when_its_file_is_out_of_reach() {
    for host in HOSTS {
        let setup = Setup::new(host);
        let real = setup.link();
        let before = fs::read_to_string(&real).unwrap();
        setup.connect();
        assert!(setup.live().is_symlink());
        assert!(fs::read_to_string(&real).unwrap().contains("overcoil"));
        // Both copies are beside the link, and none beside the file it leads to.
        assert_eq!(fs::read_to_string(setup.original()).unwrap(), before);
        assert_eq!(setup.remove(), Ok(Removal::Removed));
        assert!(setup.live().is_symlink());
        assert_eq!(fs::read_dir(real.parent().unwrap()).unwrap().count(), 1);

        // A folder Overcoil can't write in, as a package manager's is: Connect puts a file in
        // the link's place, as it always did, and a removal through such a link changes nothing.
        let setup = Setup::new(host);
        let real = setup.link();
        let folder = real.parent().unwrap().to_owned();
        set_mode(&folder, 0o555);
        let writable = fs::write(folder.join("probe"), "").is_ok();
        if !writable {
            setup.connect();
            assert!(!setup.live().is_symlink());
            assert!(!fs::read_to_string(&real).unwrap().contains("overcoil"));
            assert_eq!(setup.remove(), Ok(Removal::Removed));
        }
        set_mode(&folder, 0o755);

        let setup = Setup::connected(host);
        let real = setup.link();
        let folder = real.parent().unwrap().to_owned();
        let before = held(&real);
        set_mode(&folder, 0o555);
        if !writable {
            assert_eq!(setup.remove(), Err(RemovalFailure::File));
        }
        set_mode(&folder, 0o755);
        if !writable {
            assert_eq!(held(&real), before);
            assert!(setup.live().is_symlink());
        }

        // A link that leads nowhere is no file: Connect makes one in its place.
        let setup = Setup::new(host);
        fs::remove_file(setup.live()).unwrap();
        symlink("nowhere", setup.live()).unwrap();
        assert_eq!(setup.remove(), Ok(Removal::Absent));
        assert!(setup.live().is_symlink());
        setup.connect();
        assert!(!setup.live().is_symlink());
    }
}

#[test]
fn connect_edits_every_file_it_did_before() {
    // Others may write it, it has a second name, or only its own reader understands it.
    for host in HOSTS {
        let setup = Setup::new(host);
        set_mode(&setup.live(), 0o666);
        fs::hard_link(setup.live(), setup.home.join("second")).unwrap();
        setup.connect();
        assert!(matches!(held(&setup.live()), Held::File(_, 0o666)));
        assert_eq!(setup.remove(), Ok(Removal::Removed));
    }
    for (host, text) in [
        (AgentHost::ClaudeCode, "{\"a\":1,\"a\":2}"),
        (AgentHost::Codex, "broken = [\n"),
    ] {
        let setup = Setup::new(host);
        setup.write(text);
        setup.connect();
        let connected = setup.text();
        assert_eq!(setup.remove(), Err(RemovalFailure::Unclear));
        assert_eq!(setup.text(), connected);
        assert!(!setup.latest().exists());
    }
}

#[test]
fn a_host_that_isnt_there_gains_nothing_from_a_removal() {
    for host in HOSTS {
        let setup = Setup::new(host);
        fs::remove_dir_all(&setup.home).unwrap();
        assert_eq!(setup.remove(), Ok(Removal::Absent));
        assert!(!setup.home.exists());
        // Something there that is no file is left alone.
        fs::create_dir_all(setup.live()).unwrap();
        assert_eq!(setup.remove(), Err(RemovalFailure::File));
    }
}

#[test]
fn the_installed_programs_are_the_two_applications_folders() {
    assert_eq!(
        installed_programs(Path::new("/Users/someone")),
        [
            Path::new("/Users/someone/Applications/Overcoil.app/Contents/Helpers/overcoil"),
            Path::new("/Applications/Overcoil.app/Contents/Helpers/overcoil"),
        ]
    );
}

#[test]
fn only_the_servers_own_bytes_are_taken_out() {
    let edited = |host, text: &str| without_server(host, text, &[PathBuf::from("/a#b")]);
    let taken = |text: &str| Some(Edited::Text(text.to_owned()));

    let values = "command = \"/a#b\"\nargs = [\"mcp\", \"--client\", \"codex\"]\n";
    let block = format!("[mcp_servers.overcoil]\n{values}");
    let inline = "{ command = \"/a#b\", args = [\"mcp\", \"--client\", \"codex\"] }";
    for (text, left) in [
        (block.trim_end().to_owned(), ""),
        // The same lines inside a string are the string's.
        (
            format!("note = '''\n{block}'''\n{block}# after\n"),
            &*format!("note = '''\n{block}'''\n# after\n"),
        ),
        // The table's lines can stand apart from each other and from the header above them.
        (
            format!("[mcp_servers]\n{block}\n\n[x]\n"),
            "[mcp_servers]\n\n\n[x]\n",
        ),
        (
            "x = 1\nmcp_servers.overcoil.command = '/a#b'\ny = 2\nmcp_servers.overcoil.args = ['mcp', '--client', 'codex']"
                .to_owned(),
            "x = 1\ny = 2\n",
        ),
        (
            format!("mcp_servers = {{ overcoil = {inline} , b = {{}} }}\n"),
            "mcp_servers = {   b = {} }\n",
        ),
        (
            format!("mcp_servers = {{ b = {{}}, overcoil = {inline} }}\n"),
            "mcp_servers = { b = {}  }\n",
        ),
        (
            format!("mcp_servers = {{ overcoil = {inline} }}\n"),
            "mcp_servers = {  }\n",
        ),
        (
            format!("[mcp_servers]\r\n\tovercoil = {inline} # mine"),
            "[mcp_servers]\r\n# mine",
        ),
    ] {
        assert_eq!(edited(AgentHost::Codex, &text), taken(left), "{text}");
    }
    for different in [
        format!("{block}[mcp_servers.overcoil.env]\n"),
        format!("{block}enabled = true\n"),
        "[mcp_servers.overcoil]\n".to_owned(),
        "[[mcp_servers.overcoil]]\n".to_owned(),
        "[mcp_servers]\novercoil = 1\n".to_owned(),
        block.replace("/a#b", "a#b"),
        block.replace("[\"mcp\", ", "[\"mcp\", \"-v\", "),
    ] {
        assert_eq!(
            edited(AgentHost::Codex, &different),
            Some(Edited::Different),
            "{different}"
        );
    }
    for absent in ["", " \n", "# [mcp_servers.overcoil]\n", "mcp_servers = 1\n"] {
        assert_eq!(edited(AgentHost::Codex, absent), Some(Edited::Absent));
    }
    for unclear in [
        format!("{block}{block}"),
        format!("{block}x"),
        format!("mcp_servers.overcoil.command = \"x\"\n{block}"),
    ] {
        assert_eq!(edited(AgentHost::Codex, &unclear), None, "{unclear}");
    }

    let entry = "\"overcoil\" : {\"env\":{}, \"command\":\"/a#b\",\"type\":\"stdio\",\"args\":[\"mcp\",\"--client\",\"claude-code\"]}";
    for (text, left) in [
        // The comma after it goes where there is one, the one before otherwise, and the spacing
        // on either side stays.
        (
            format!("{{\"mcpServers\" : {{ {entry} , \"b\": [1, \"}}\"] }} }}"),
            "{\"mcpServers\" : {   \"b\": [1, \"}\"] } }",
        ),
        (
            format!("{{\"mcpServers\":{{\"a\":{{}} , {entry}\n}}}}"),
            "{\"mcpServers\":{\"a\":{}  \n}}",
        ),
        (
            format!("{{\"x\\\\\":\"\\\"{{\",\"n\":-1.5e3,\"mcpServers\":{{{entry}}}}}"),
            "{\"x\\\\\":\"\\\"{\",\"n\":-1.5e3,\"mcpServers\":{}}",
        ),
    ] {
        assert_eq!(edited(AgentHost::ClaudeCode, &text), taken(left), "{text}");
    }
    for absent in ["", "{}", "[]", "{\"mcpServers\":[]}", "{\"overcoil\":{}}"] {
        assert_eq!(edited(AgentHost::ClaudeCode, absent), Some(Edited::Absent));
    }
    for unclear in [
        format!("{{\"a\":{{\"b\":1,\"b\":1}},\"mcpServers\":{{{entry}}}}}"),
        format!("{{\"mcpServers\":{{}},\"mcp\\u0053ervers\":{{{entry}}}}}"),
        format!("{{\"mcpServers\":{{{entry}}}}} // note"),
    ] {
        assert_eq!(edited(AgentHost::ClaudeCode, &unclear), None, "{unclear}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn an_access_control_list_stays_with_the_file() {
    for host in HOSTS {
        let setup = Setup::new(host);
        let status = std::process::Command::new("/bin/chmod")
            .args(["+a", "everyone deny execute"])
            .arg(setup.live())
            .status()
            .unwrap();
        assert!(status.success());
        setup.connect();
        assert_eq!(setup.remove(), Ok(Removal::Removed));
        let listed = std::process::Command::new("/bin/ls")
            .arg("-le")
            .arg(setup.live())
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&listed.stdout).contains("everyone deny execute"));
    }
}
