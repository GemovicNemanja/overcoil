//! Routine state (`spec/results/run-directories.md`, Routine state): the per-command directory a
//! run receives as `OC_STATE_DIR`. The runtime decides nothing from what is in it. It measures
//! the directory after each run, bounded, so the command's object can say when it is over the
//! bound; it lists and reads its files for `state.list` and `state.read`; and it resets it when
//! the person decides so, keeping one backup. Nothing here follows a
//! symbolic link, and nothing reaches outside `<support>/state`.

use std::fs;
use std::io;
use std::path::Path;

use overcoil_store::artifacts::RoutineStateRow;

/// The size bound of a command's state directory.
pub const MAX_BYTES: u64 = 67_108_864;

/// The file-count bound of a command's state directory.
pub const MAX_FILES: u64 = 10_000;

/// Measures a state directory: the regular files under it and their total size, without
/// following a link. The walk stops as soon as either bound is passed, so a directory over the
/// bound reports at least that much and no more work is done. A directory that is absent, or
/// that is not a real directory, measures empty.
pub fn measure(dir: &Path, measured_at: i64) -> RoutineStateRow {
    let mut row = RoutineStateRow {
        size_bytes: 0,
        files: 0,
        over_limit: false,
        measured_at,
    };
    if is_real_dir(dir) {
        walk(dir, &mut row);
    }
    row
}

fn walk(dir: &Path, row: &mut RoutineStateRow) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if row.over_limit {
            return;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let kind = meta.file_type();
        if kind.is_dir() {
            walk(&entry.path(), row);
        } else if kind.is_file() {
            row.files += 1;
            row.size_bytes = row.size_bytes.saturating_add(meta.len());
            row.over_limit = row.files > MAX_FILES || row.size_bytes > MAX_BYTES;
        }
    }
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// The regular files under a state directory, each with its path relative to the directory,
/// `/`-separated, and its size, ordered by path byte for byte (`spec/protocol/operations.md`,
/// `state.list`). Only real directories are entered and no link is followed, so a link counts
/// for nothing; a directory that is absent or not a real directory lists nothing.
pub fn files(dir: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    if is_real_dir(dir) {
        list_into(dir, "", &mut found);
    }
    found.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    found
}

fn list_into(dir: &Path, prefix: &str, found: &mut Vec<(String, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        let relative = format!("{prefix}{name}");
        let kind = meta.file_type();
        if kind.is_dir() {
            list_into(&entry.path(), &format!("{relative}/"), found);
        } else if kind.is_file() {
            found.push((relative, meta.len()));
        }
    }
}

/// Opens a regular file inside a state directory for reading, by its path relative to the
/// directory: every directory from the state directory down is a real directory, the file is
/// opened without following a link, and the path still names the file that was opened. Anything
/// else answers none (`spec/protocol/operations.md`, `state.read`).
pub fn open_file(dir: &Path, path: &str) -> Option<fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let segments: Vec<&str> = path.split('/').collect();
    if path.is_empty()
        || path.contains('\0')
        || segments
            .iter()
            .any(|segment| segment.is_empty() || *segment == "." || *segment == "..")
    {
        return None;
    }
    let mut dirs = vec![dir.to_path_buf()];
    for segment in &segments[..segments.len() - 1] {
        let next = dirs[dirs.len() - 1].join(segment);
        dirs.push(next);
    }
    if !dirs.iter().all(|dir| is_real_dir(dir)) {
        return None;
    }
    let target = dir.join(path);
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&target)
        .ok()?;
    let opened = file.metadata().ok()?;
    if !opened.file_type().is_file() {
        return None;
    }
    let at_path = fs::symlink_metadata(&target).ok()?;
    let same = at_path.dev() == opened.dev() && at_path.ino() == opened.ino();
    (same && dirs.iter().all(|dir| is_real_dir(dir))).then_some(file)
}

/// The person's reset: `<command id>` is copied to `<command id>.backup` beside it, replacing an
/// earlier backup, regular files and directories only; then everything inside `<command id>` is
/// removed and an empty directory with mode 0700 is left. Answers whether a backup was made: a
/// command with no state directory gets an empty one and none.
pub fn reset(root: &Path, command_id: &str) -> io::Result<bool> {
    let dir = root.join(command_id);
    let backup = root.join(format!("{command_id}.backup"));
    remove_any(&backup)?;
    let backed_up = if is_real_dir(&dir) {
        copy_tree(&dir, &backup)?;
        empty(&dir)?;
        true
    } else {
        // Something other than a directory at the path is removed as it is, never followed.
        remove_any(&dir)?;
        false
    };
    create_private(&dir)?;
    Ok(backed_up)
}

fn create_private(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    match fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// Removes whatever is at `path` without following it: a directory with its contents, anything
/// else as itself.
fn remove_any(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Removes everything inside a real directory and keeps the directory.
fn empty(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        remove_any(&entry?.path())?;
    }
    Ok(())
}

/// Copies regular files and directories from `from` to a new `to`, neither following nor
/// recreating a link; any other kind of entry is left out.
fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    create_private(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("overcoil-state-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("state")).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_bounds_are_the_contracts() {
        assert_eq!(MAX_BYTES, 67_108_864);
        assert_eq!(MAX_FILES, 10_000);
    }

    /// At the file bound a directory is within it; one file more is over, and the walk stops
    /// there. A link to a large file outside counts for nothing.
    #[test]
    fn a_directory_is_over_the_bound_one_file_past_it() {
        let scratch = Scratch::new("files");
        let dir = scratch.0.join("state").join("command");
        fs::create_dir_all(dir.join("nested")).unwrap();
        for index in 0..MAX_FILES {
            fs::write(dir.join("nested").join(index.to_string()), b"").unwrap();
        }
        let outside = scratch.0.join("big");
        fs::write(&outside, vec![0u8; 1024]).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("link")).unwrap();
        let at_bound = measure(&dir, 7);
        assert_eq!(
            (
                at_bound.files,
                at_bound.size_bytes,
                at_bound.over_limit,
                at_bound.measured_at
            ),
            (MAX_FILES, 0, false, 7)
        );
        fs::write(dir.join("one-more"), b"x").unwrap();
        let over = measure(&dir, 8);
        assert!(over.over_limit);
        assert_eq!(over.files, MAX_FILES + 1);
        assert_eq!(measure(&scratch.0.join("absent"), 9).files, 0);
    }

    #[test]
    fn a_directory_is_over_the_bound_one_byte_past_it() {
        let scratch = Scratch::new("bytes");
        let dir = scratch.0.join("state").join("command");
        fs::create_dir_all(&dir).unwrap();
        let file = fs::File::create(dir.join("big")).unwrap();
        file.set_len(MAX_BYTES).unwrap();
        assert!(!measure(&dir, 0).over_limit);
        file.set_len(MAX_BYTES + 1).unwrap();
        let over = measure(&dir, 0);
        assert!(over.over_limit);
        assert_eq!(over.size_bytes, MAX_BYTES + 1);
    }

    /// Listing walks real directories only, in byte order, and leaves a link out; opening
    /// refuses a link, a path through one, a directory and a path that leaves the directory.
    #[test]
    fn reading_never_follows_a_link_or_leaves_the_directory() {
        let scratch = Scratch::new("read");
        let dir = scratch.0.join("state").join("command");
        fs::create_dir_all(dir.join("b")).unwrap();
        fs::write(dir.join("b").join("z"), b"zz").unwrap();
        fs::write(dir.join("Z"), b"upper").unwrap();
        fs::write(dir.join("a.json"), b"{}").unwrap();
        let outside = scratch.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("secret"), b"not the command's").unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), dir.join("link")).unwrap();
        std::os::unix::fs::symlink(&outside, dir.join("through")).unwrap();
        assert_eq!(
            files(&dir),
            vec![
                ("Z".to_owned(), 5),
                ("a.json".to_owned(), 2),
                ("b/z".to_owned(), 2)
            ]
        );
        assert!(open_file(&dir, "b/z").is_some());
        for refused in [
            "link",
            "through/secret",
            "b",
            "../command/a.json",
            "b/../a.json",
            "",
            "/a.json",
        ] {
            assert!(open_file(&dir, refused).is_none(), "{refused}");
        }
        assert!(files(&scratch.0.join("absent")).is_empty());
        assert!(files(&dir.join("link")).is_empty());
    }

    /// A state path that is a link is removed as a link and replaced by an empty directory; what
    /// it pointed at is untouched and never copied.
    #[test]
    fn a_reset_never_follows_a_link() {
        let scratch = Scratch::new("link");
        let root = scratch.0.join("state");
        let outside = scratch.0.join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep"), b"mine").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("command")).unwrap();
        assert!(!reset(&root, "command").unwrap(), "nothing to back up");
        assert!(fs::symlink_metadata(root.join("command")).unwrap().is_dir());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"mine");
        assert!(!root.join("command.backup").exists());
    }
}
