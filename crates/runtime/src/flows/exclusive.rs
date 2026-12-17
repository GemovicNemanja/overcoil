//! `exclusive` names (`spec/policy/flows.md`, conflicts and `exclusive`): a run whose command
//! declares a name waits in `queued` while another run whose command declares the same name is
//! past its boundary, or is waiting and was recorded before it. A name is a one-at-a-time
//! resource, so a run of the same command holding it counts too: two steps naming one child, a
//! fan-out's items and a command allowed parallel runs all take the name in turn.
//!
//! Only a version 2 work command declares a name, so the boundary of a run of one, a step run's
//! or a run a client or a schedule requested, is where a run checks its names. The runs it waits
//! behind are every other run the store holds ahead of it (`Store::other_runs_ahead`), whatever
//! surface requested them, a flow's step runs included; each one's names are read from the bytes
//! of the revision it runs, which pin them, since `exclusive` is covered by the executable
//! digest.

use std::collections::BTreeSet;

use overcoil_format::v2::Kind;
use overcoil_format::{Document, parse_document};
use overcoil_store::flows::RunAhead;

/// The `exclusive` names a command's source declares: none unless it is a valid version 2 work
/// command, the only kind that declares any. The format refuses the member on a service, which
/// would hold a name for its whole scope, and on a flow (`spec/format/runners.md`).
pub(crate) fn names(source: &[u8]) -> BTreeSet<String> {
    match parse_document(source).document {
        Some(Document::V2(command)) if command.kind == Kind::Work => command
            .frontmatter
            .exclusive
            .clone()
            .unwrap_or_default()
            .into_iter()
            .collect(),
        _ => BTreeSet::new(),
    }
}

/// The runs ahead that hold one of `names`, in the order given: each run whose revision declares
/// one of them, of any command. A run whose bytes the store no longer holds declares none it can
/// read.
pub(crate) fn holders<'a>(names: &BTreeSet<String>, ahead: &'a [RunAhead]) -> Vec<&'a str> {
    if names.is_empty() {
        return Vec::new();
    }
    ahead
        .iter()
        .filter(|run| {
            run.source
                .as_deref()
                .is_some_and(|source| !names.is_disjoint(&self::names(source)))
        })
        .map(|run| run.run_id.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(id: &str, exclusive: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: work\ntitle: Work\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 10\n{exclusive}---\n\n# Work\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n"
        )
        .into_bytes()
    }

    fn ahead(run_id: &str, source: Option<Vec<u8>>) -> RunAhead {
        RunAhead {
            run_id: run_id.to_owned(),
            command_id: "c".to_owned(),
            source,
        }
    }

    #[test]
    fn only_a_version_2_work_command_declares_names() {
        let declares = work(
            "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102",
            "exclusive: [disk, gpu]\n",
        );
        assert_eq!(
            names(&declares),
            BTreeSet::from(["disk".to_owned(), "gpu".to_owned()])
        );
        assert!(names(&work("9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102", "")).is_empty());
        assert!(names(b"not a command").is_empty());
    }

    #[test]
    fn a_run_holding_a_shared_name_is_a_holder() {
        let disk = work(
            "9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102",
            "exclusive: [disk]\n",
        );
        let gpu = work("9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809103", "exclusive: [gpu]\n");
        let runs = [
            ahead("run_disk", Some(disk.clone())),
            ahead("run_gpu", Some(gpu)),
            ahead("run_gone", None),
            ahead("run_disk_again", Some(disk)),
        ];
        let wanted = BTreeSet::from(["disk".to_owned()]);
        assert_eq!(holders(&wanted, &runs), ["run_disk", "run_disk_again"]);
        assert!(holders(&BTreeSet::new(), &runs).is_empty());
    }
}
