//! The privacy grants a run without approval would start with: what the `runtime.privacy_grants`
//! probe asks macOS for each program such a run starts from (`spec/protocol/operations.md`,
//! diagnostics; `spec/decisions/0028-give-each-command-its-own-privacy-identity.md`).
//!
//! The probe starts the program as a run without approval starts, with its responsibility
//! disclaimed, and has it replace itself with a probe program in `Overcoil.app`, which asks
//! `TCCAccessPreflight` about each of [`SERVICES`] and writes one line per service: its full name
//! and the daemon's answer. macOS judges the probe program as the program that replaced itself
//! with it, so the answers are that program's grants. The platform runs it
//! ([`crate::unapproved::Platform::preflight`]); this module says what it starts and reads what
//! it wrote.

use std::path::{Path, PathBuf};

/// A privacy service the probe asks about.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Service {
    /// How the finding's `details` name it.
    pub name: &'static str,
    /// The privacy daemon's name for it.
    pub tcc: &'static str,
}

/// The services a run without approval could reach through a grant a person gave its program,
/// in the order the finding lists them: Full Disk Access, the Documents, Desktop and Downloads
/// folders, removable and network volumes, Accessibility, Screen Recording and Input Monitoring.
pub const SERVICES: [Service; 9] = [
    Service {
        name: "full_disk_access",
        tcc: "kTCCServiceSystemPolicyAllFiles",
    },
    Service {
        name: "documents",
        tcc: "kTCCServiceSystemPolicyDocumentsFolder",
    },
    Service {
        name: "desktop",
        tcc: "kTCCServiceSystemPolicyDesktopFolder",
    },
    Service {
        name: "downloads",
        tcc: "kTCCServiceSystemPolicyDownloadsFolder",
    },
    Service {
        name: "removable_volumes",
        tcc: "kTCCServiceSystemPolicyRemovableVolumes",
    },
    Service {
        name: "network_volumes",
        tcc: "kTCCServiceSystemPolicyNetworkVolumes",
    },
    Service {
        name: "accessibility",
        tcc: "kTCCServiceAccessibility",
    },
    Service {
        name: "screen_recording",
        tcc: "kTCCServiceScreenCapture",
    },
    Service {
        name: "input_monitoring",
        tcc: "kTCCServiceListenEvent",
    },
];

/// What the privacy daemon would answer a program for a service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// `0`: the program holds the grant.
    Granted,
    /// `1`: the person or a policy refused it.
    Refused,
    /// `2`: nobody decided, so a request would meet a dialog.
    Undecided,
}

impl Answer {
    fn of(code: &str) -> Option<Self> {
        match code {
            "0" => Some(Self::Granted),
            "1" => Some(Self::Refused),
            "2" => Some(Self::Undecided),
            _ => None,
        }
    }
}

/// Every service's answer for one program, in [`SERVICES`]' order.
pub type Answers = Vec<(&'static Service, Answer)>;

/// The probe program's first argument, which the runtime helper's executable answers before it
/// reads anything else.
pub const PREFLIGHT_OPTION: &str = "--privacy-preflight";

/// The arguments the program a run without approval starts from, a Bash, gets so it replaces
/// itself with `probe`, which then asks about every service. Bash reads no startup file.
pub fn arguments(probe: &Path) -> Vec<String> {
    let mut args: Vec<String> = overcoil_engine::bash::FLAGS
        .iter()
        .map(|flag| (*flag).to_owned())
        .collect();
    args.extend([
        "-c".to_owned(),
        "exec \"$@\"".to_owned(),
        "overcoil-privacy-probe".to_owned(),
        probe.to_string_lossy().into_owned(),
        PREFLIGHT_OPTION.to_owned(),
    ]);
    args.extend(SERVICES.iter().map(|service| service.tcc.to_owned()));
    args
}

/// The answers the probe program wrote: a line `<service> <answer>` for each of [`SERVICES`], in
/// any order. None when a service is missing, named twice, unknown or answered with anything but
/// `0`, `1` or `2`, which is what a program that isn't the probe, or a probe without the call,
/// writes.
pub fn read_answers(stdout: &[u8]) -> Option<Answers> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut answers: Vec<Option<Answer>> = vec![None; SERVICES.len()];
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (name, code) = line.split_once(' ')?;
        let index = SERVICES.iter().position(|service| service.tcc == name)?;
        let slot = answers.get_mut(index)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(Answer::of(code)?);
    }
    SERVICES
        .iter()
        .zip(answers)
        .map(|(service, answer)| answer.map(|answer| (service, answer)))
        .collect()
}

/// The lines the probe program writes for `answered`, a service's full name and the daemon's
/// answer for it, one per service it was asked about; a name that isn't one of [`SERVICES`] is
/// left out.
pub fn write_answers(answered: &[(&str, i32)]) -> String {
    answered
        .iter()
        .filter(|(name, _)| SERVICES.iter().any(|service| service.tcc == *name))
        .map(|(name, answer)| format!("{name} {answer}\n"))
        .collect()
}

/// A program a run without approval starts from, as the probe asks about it: the shared copy of
/// the bundled Bash, or a command's bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// What the finding names: `<support>/bash/bash`, or the command's bundle.
    pub path: PathBuf,
    /// The command whose bundle it is, none for the shared copy.
    pub command_id: Option<String>,
    /// What the probe starts, none when it isn't the runtime's own and couldn't be made so.
    pub start: Option<PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_replaces_bash_with_the_probe_program_and_names_every_service() {
        let args = arguments(Path::new("/Applications/Overcoil.app/probe"));
        assert_eq!(
            &args[..7],
            [
                "--noprofile",
                "--norc",
                "-c",
                "exec \"$@\"",
                "overcoil-privacy-probe",
                "/Applications/Overcoil.app/probe",
                PREFLIGHT_OPTION
            ]
        );
        assert_eq!(args.len(), 7 + SERVICES.len());
    }

    #[test]
    fn answers_are_read_only_when_every_service_is_answered_once() {
        let every: Vec<(&str, i32)> = SERVICES
            .iter()
            .enumerate()
            .map(|(index, service)| (service.tcc, i32::try_from(index % 3).unwrap()))
            .collect();
        let written = write_answers(&every);
        let read = read_answers(written.as_bytes()).unwrap();
        assert_eq!(read.len(), SERVICES.len());
        assert_eq!(read[0], (&SERVICES[0], Answer::Granted));
        assert_eq!(read[1], (&SERVICES[1], Answer::Refused));
        assert_eq!(read[2], (&SERVICES[2], Answer::Undecided));
        let reversed: String = written
            .lines()
            .rev()
            .map(|line| format!("{line}\n"))
            .collect();
        assert_eq!(read_answers(reversed.as_bytes()), Some(read));

        let first = format!("{} 0\n", SERVICES[0].tcc);
        for broken in [
            String::new(),
            "the bundled bash\n".to_owned(),
            written.replacen(" 0\n", " 3\n", 1),
            format!("{written}{first}"),
            written
                .lines()
                .skip(1)
                .map(|line| format!("{line}\n"))
                .collect(),
            format!("{written}kTCCServiceCamera 0\n"),
        ] {
            assert_eq!(read_answers(broken.as_bytes()), None, "{broken:?}");
        }
        assert_eq!(read_answers(b"\xff"), None);
        assert_eq!(write_answers(&[("kTCCServiceCamera", 0)]), "");
    }
}
