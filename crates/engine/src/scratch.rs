//! A flow's scratch folder, `OC_FLOW_DIR`: the one folder every step of a flow and of its
//! sub-flows shares for files no binding carries (`spec/results/run-directories.md`, A flow's
//! scratch folder; `ARCHITECTURE.md` §7.2).
//!
//! It is `<support>/flows/<run id>`, named after the flow run that owns it. Nothing here reads
//! inside it: it is not redacted, measured, listed or kept, and it confines nothing. The runtime
//! creates it after the flow's dispatch commit, removes it once the flow has ended and no step
//! run has a process left in its group, and sweeps the folders of flows that are no longer
//! running at startup; which run owns a folder and when it ended are the runtime's to know.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

/// The folder under the application-support directory that holds every scratch folder.
pub const FLOWS_DIR: &str = "flows";

/// The scratch folder of the flow run `run_id`, or none when the ID isn't one path segment that
/// names an entry of its own: empty, `.`, `..`, or holding `/` or U+0000.
pub fn folder(support: &Path, run_id: &str) -> Option<PathBuf> {
    is_segment(run_id).then(|| support.join(FLOWS_DIR).join(run_id))
}

fn is_segment(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Creates the scratch folder empty, with mode `0700`, and `<support>/flows` with the same mode
/// when it is missing. The folder must not exist yet, and `<support>/flows` must be a real
/// directory, never a link, so the folder is created where the runtime will remove it.
pub fn create(folder: &Path) -> io::Result<()> {
    let parent = folder
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no parent folder"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    let kind = fs::symlink_metadata(parent)?.file_type();
    if !kind.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the flows folder is not a directory",
        ));
    }
    fs::DirBuilder::new().mode(0o700).create(folder)
}

/// Removes the scratch folder and everything in it. A symbolic link, inside it or at its own
/// path, is removed as a link and never followed, so nothing it points at is touched. A folder
/// that is already gone is no error.
pub fn remove(folder: &Path) -> io::Result<()> {
    let kind = match fs::symlink_metadata(folder) {
        Ok(meta) => meta.file_type(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if kind.is_dir() {
        fs::remove_dir_all(folder)
    } else {
        fs::remove_file(folder)
    }
}

/// The startup sweep: removes every entry of `<support>/flows` that is not the scratch folder of
/// a flow run `running` says is still running, so a flow that resumes after a restart keeps its
/// folder and a flow that ended loses it. Returns the names it removed, and the first error it
/// met after trying every entry. A missing `<support>/flows` holds nothing to sweep.
pub fn sweep(support: &Path, running: &dyn Fn(&str) -> bool) -> io::Result<Vec<String>> {
    let flows = support.join(FLOWS_DIR);
    let entries = match fs::read_dir(&flows) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut removed = Vec::new();
    let mut failed = None;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                failed.get_or_insert(error);
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        // A name that isn't UTF-8 is no run ID, so no running flow owns it.
        let owned = entry.file_name().to_str().is_some_and(running);
        if owned {
            continue;
        }
        match remove(&entry.path()) {
            Ok(()) => removed.push(name),
            Err(error) => {
                failed.get_or_insert(error);
            }
        }
    }
    removed.sort();
    match failed {
        Some(error) => Err(error),
        None => Ok(removed),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;

    use super::*;

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("overcoil-scratch-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_is_named_after_its_flow_run() {
        let support = Path::new("/support");
        assert_eq!(
            folder(support, "run-1"),
            Some(PathBuf::from("/support/flows/run-1"))
        );
        for refused in ["", ".", "..", "a/b", "a\0b"] {
            assert_eq!(folder(support, refused), None, "{refused:?}");
        }
    }

    #[test]
    fn created_private_and_empty_once() {
        let scratch = Scratch::new("create");
        let path = folder(&scratch.0, "run-1").unwrap();
        create(&path).unwrap();
        for dir in [&path, &scratch.0.join(FLOWS_DIR)] {
            assert_eq!(
                fs::metadata(dir).unwrap().permissions().mode() & 0o777,
                0o700
            );
        }
        assert_eq!(fs::read_dir(&path).unwrap().count(), 0);
        assert_eq!(
            create(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn never_created_through_a_linked_flows_folder() {
        let scratch = Scratch::new("linked");
        let elsewhere = scratch.0.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, scratch.0.join(FLOWS_DIR)).unwrap();
        assert!(create(&folder(&scratch.0, "run-1").unwrap()).is_err());
        assert_eq!(fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    /// The `ARCHITECTURE.md` §10.2 cleanup invariant for the scratch folder: links are removed as links,
    /// and what they point at outside is left whole.
    #[test]
    fn removal_never_follows_a_link() {
        let scratch = Scratch::new("remove");
        let outside = scratch.0.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep.txt"), b"kept").unwrap();
        let path = folder(&scratch.0, "run-1").unwrap();
        create(&path).unwrap();
        fs::create_dir(path.join("checkout")).unwrap();
        fs::write(path.join("checkout/dump.json"), b"{}").unwrap();
        std::os::unix::fs::symlink(&outside, path.join("to-folder")).unwrap();
        std::os::unix::fs::symlink(outside.join("keep.txt"), path.join("checkout/to-file"))
            .unwrap();
        remove(&path).unwrap();
        assert!(fs::symlink_metadata(&path).is_err());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"kept");
        remove(&path).unwrap();

        let linked = folder(&scratch.0, "run-2").unwrap();
        std::os::unix::fs::symlink(&outside, &linked).unwrap();
        remove(&linked).unwrap();
        assert!(fs::symlink_metadata(&linked).is_err());
        assert_eq!(fs::read(outside.join("keep.txt")).unwrap(), b"kept");
    }

    #[test]
    fn the_sweep_keeps_only_running_flows_folders() {
        let scratch = Scratch::new("sweep");
        assert_eq!(sweep(&scratch.0, &|_| true).unwrap(), Vec::<String>::new());
        for run in ["running", "ended", "also-ended"] {
            let path = folder(&scratch.0, run).unwrap();
            create(&path).unwrap();
            fs::write(path.join("file"), b"x").unwrap();
        }
        fs::write(scratch.0.join(FLOWS_DIR).join("stray"), b"x").unwrap();
        let removed = sweep(&scratch.0, &|run| run == "running").unwrap();
        assert_eq!(removed, ["also-ended", "ended", "stray"]);
        let left: Vec<String> = fs::read_dir(scratch.0.join(FLOWS_DIR))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(left, ["running"]);
    }
}
