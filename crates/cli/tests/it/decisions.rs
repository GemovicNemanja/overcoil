//! The command line has no way to make a human decision (`ARCHITECTURE.md` §4.5, §10.2): no command
//! approves, rejects, grants, enables or confirms, and no option carries an approval, a
//! confirmation or a presence assertion, on any command. A decision sent by a client anyway is
//! refused by the runtime's protocol endpoint, which `crates/runtime/tests/it/approval.rs` and
//! `channel.rs` cover.

use std::ffi::OsString;

use overcoil_cli::args::{self, HELP};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn argv(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    /// The usage error a command line gets, naming the argument at fault.
    pub fn refused(words: &[&str]) -> Option<String> {
        match args::parse(&argv(words)) {
            Ok(invocation) => panic!("{words:?} parsed as {:?}", invocation.command.name()),
            Err(usage) => usage.argument,
        }
    }
}

use helpers::*;

#[test]
fn no_command_makes_a_decision() {
    for word in [
        "approve",
        "admit",
        "reject",
        "grant",
        "enable",
        "confirm",
        "decline",
        "decide",
        "pending",
        "challenge",
        "enroll",
        "revoke",
        "disable",
        "restore",
        "settings",
        "parallel",
        "share",
    ] {
        assert_eq!(refused(&[word, "x"]), Some(word.to_owned()), "{word}");
        assert!(!HELP.contains(&format!("  {word} ")), "{word} in the help");
    }
    // Enrolling only asks; the person approves, rejects and revokes in the app, so the client
    // family has no subcommand for any of those.
    for word in ["approve", "reject", "revoke", "pending", "grant"] {
        assert_eq!(refused(&["client", word]), Some(word.to_owned()), "{word}");
        assert!(
            !HELP.contains(&format!("client {word}")),
            "{word} in the help"
        );
    }
    // Sharing a repair package is the person's decision: `repair` builds and shows a package
    // and has no subcommand or option that shares one.
    assert_eq!(
        refused(&["repair", "share", "p", "x"]),
        Some("p".to_owned())
    );
    for option in ["--share", "--share-with"] {
        assert!(refused(&["repair", "x", option, "y"]).is_some(), "{option}");
        assert!(!HELP.contains(option), "{option} in the help");
    }
    // Enabling, reconnecting, pausing, resuming, editing and removing a schedule are the
    // person's decisions in the app, and a schedule is an entry of its command's file:
    // `schedule` lists and shows, and nothing else.
    for word in [
        "propose",
        "enable",
        "reconnect",
        "pause",
        "resume",
        "edit",
        "remove",
        "decide",
        "approve",
    ] {
        assert_eq!(
            refused(&["schedule", word, "sch_01j8x3k9m2p4q6r8s0t2v4w6y8"]),
            Some(word.to_owned()),
            "{word}"
        );
        assert!(
            !HELP.contains(&format!("schedule {word}")),
            "{word} in the help"
        );
    }
    for option in ["--enable", "--enabled", "--generation"] {
        assert!(refused(&["schedule", "list", option]).is_some(), "{option}");
        assert!(!HELP.contains(option), "{option} in the help");
    }
    // Parallel runs are allowed only in the app: no option on `run` or anywhere else sets them.
    for option in ["--parallel", "--allow-parallel-runs"] {
        assert!(refused(&["run", "x", option]).is_some(), "{option}");
        assert!(!HELP.contains(option), "{option} in the help");
    }
}

#[test]
fn no_option_carries_a_decision_on_any_command() {
    let commands: [&[&str]; 15] = [
        &["run", "base-command"],
        &["preview", "base-command"],
        &["run", "status", "run_01j8x3n1b3c5d7e9f1g3h5j7k9"],
        &["new", "--root", "r", "--path", "p.md", "--file", "-"],
        &[
            "edit",
            "base-command",
            "--file",
            "-",
            "--expect-revision",
            "x",
        ],
        &["adopt", "r/p.md", "--expect-revision", "x"],
        &["client", "list"],
        &["client", "enroll", "--name", "agent", "--wait"],
        &["run", "cancel", "run_01j8x3n1b3c5d7e9f1g3h5j7k9"],
        &["history", "--kind", "proposal"],
        &["root", "list"],
        &["profile", "list"],
        &["profile", "show", "homebrew"],
        &["schedule", "list"],
        &["schedule", "show", "sch_01j8x3k9m2p4q6r8s0t2v4w6y8"],
    ];
    for command in commands {
        // The command line parses as written, so each refusal below is the option's.
        assert!(args::parse(&argv(command)).is_ok(), "{command:?}");
        for option in [
            "--approve",
            "--human",
            "--yes",
            "--confirm",
            "--presence",
            "--fingerprint",
            "--policy",
            "--grant",
        ] {
            let mut words = command.to_vec();
            words.push(option);
            assert_eq!(
                refused(&words),
                Some(option.to_owned()),
                "{command:?} {option}"
            );
        }
    }
}
