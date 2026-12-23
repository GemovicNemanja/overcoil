//! Reading and replacing a host's configuration file (`spec/storage/host-cleanup.md`, replacing
//! a file). A file is replaced by exchanging it for a staged one, which hands back whatever was
//! there, so a version another program saved after the file was read comes out whole and goes
//! back. A configuration that is a link stays one: the file it leads to is what is edited.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// How often another program's versions are put back before one is left beside the file.
const EXCHANGES: usize = 10;

/// What replacing a file takes of the platform, behind an interface tests fake.
pub trait Exchange {
    /// Exchanges two files' names in one step, following no link.
    fn swap(&self, a: &Path, b: &Path) -> io::Result<()>;
    /// Gives the file at `to` the group, access control list and extended attributes of the one
    /// at `from`.
    fn copy_access(&self, from: &Path, to: &Path) -> io::Result<()>;
}

/// The Mac's own calls.
#[cfg(target_os = "macos")]
pub struct MacExchange;

#[cfg(target_os = "macos")]
impl Exchange for MacExchange {
    fn swap(&self, a: &Path, b: &Path) -> io::Result<()> {
        overcoil_platform_macos::exchange::swap(a, b)
    }

    fn copy_access(&self, from: &Path, to: &Path) -> io::Result<()> {
        overcoil_platform_macos::exchange::copy_access(from, to)
    }
}

/// A configuration file as it was read.
pub(super) struct Document {
    /// The file itself, past any link its configured path is.
    pub path: PathBuf,
    pub mode: u32,
    pub bytes: Vec<u8>,
}

/// Why a file wasn't replaced.
#[derive(Debug)]
pub(super) enum Unsaved {
    /// Another program saved the file since it was read; its version is the live one.
    Overtaken,
    Failed(io::Error),
}

impl From<io::Error> for Unsaved {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Reads the file at `path`, through a link; none when nothing is there or the link leads
/// nowhere.
pub(super) fn read(path: &Path) -> io::Result<Option<Document>> {
    let found = (|| {
        let path = if path.is_symlink() {
            fs::canonicalize(path)?
        } else {
            path.to_owned()
        };
        let facts = fs::metadata(&path)?;
        if !facts.is_file() {
            return Err(io::Error::from(ErrorKind::InvalidInput));
        }
        Ok(Document {
            mode: facts.permissions().mode() & 0o777,
            bytes: fs::read(&path)?,
            path,
        })
    })();
    match found {
        Ok(document) => Ok(Some(document)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Replaces `document` with `bytes`, its permissions, group, access control list and attributes
/// kept, unless another program saved it since.
pub(super) fn replace(
    platform: &dyn Exchange,
    document: &Document,
    bytes: &[u8],
) -> Result<(), Unsaved> {
    let staged = Staged::write(&document.path, bytes, document.mode, |staged| {
        platform.copy_access(&document.path, staged)
    })?;
    if !holds(&document.path, &document.bytes) {
        return Err(Unsaved::Overtaken);
    }
    platform.swap(&staged.path, &document.path)?;
    if holds(&staged.path, &document.bytes) {
        sync_folder(&document.path);
        return Ok(());
    }
    // Another program's version came out, so it goes back. What that takes out in turn is what
    // the exchange before it put there, unless somebody saved yet again: then that later version
    // goes back too, until nobody did.
    let mut live = Some(bytes.to_vec());
    let mut taken = fs::read(&staged.path).ok();
    for _ in 0..EXCHANGES {
        if platform.swap(&staged.path, &document.path).is_err() {
            break;
        }
        let out = fs::read(&staged.path).ok();
        if out.is_some() && out == live {
            return Err(Unsaved::Overtaken);
        }
        live = std::mem::replace(&mut taken, out);
    }
    // What is left beside the file may be somebody's latest version, so it stays there.
    staged.keep();
    Err(Unsaved::Overtaken)
}

/// Creates the file at `path`, which only its owner can read, unless another program made it
/// first. A link there that leads nowhere is replaced.
pub(super) fn create(path: &Path, bytes: &[u8]) -> Result<(), Unsaved> {
    let staged = Staged::write(path, bytes, 0o600, |_| Ok(()))?;
    if !path.is_symlink() {
        match fs::hard_link(&staged.path, path) {
            Ok(()) => {
                sync_folder(path);
                return Ok(());
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                return Err(Unsaved::Overtaken);
            }
            // A volume without hard links.
            Err(_) => {}
        }
    }
    staged.rename_over(path)
}

/// Writes the file at `path` whole by renaming a staged one over whatever has the name.
pub(super) fn overwrite(path: &Path, bytes: &[u8], mode: u32) -> Result<(), Unsaved> {
    Staged::write(path, bytes, mode, |_| Ok(()))?.rename_over(path)
}

/// Whether the regular file at `path` holds exactly `bytes`.
fn holds(path: &Path, bytes: &[u8]) -> bool {
    fs::symlink_metadata(path).is_ok_and(|facts| facts.is_file())
        && fs::read(path).is_ok_and(|found| found == bytes)
}

/// Flushes the entries of the folder `path` is in. The files themselves are flushed before they
/// take a name, so a failure here loses the edit at worst, never a file.
fn sync_folder(path: &Path) {
    if let Some(folder) = path.parent().and_then(|folder| fs::File::open(folder).ok()) {
        let _ = folder.sync_all();
    }
}

/// A file staged beside the one it is for, removed when dropped.
struct Staged {
    path: PathBuf,
    kept: bool,
}

impl Staged {
    /// Writes and flushes the staged file. Only its owner can read it until its last step gives
    /// it `mode`.
    fn write(
        beside: &Path,
        bytes: &[u8],
        mode: u32,
        prepare: impl FnOnce(&Path) -> io::Result<()>,
    ) -> io::Result<Self> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let name = beside
            .file_name()
            .ok_or(ErrorKind::InvalidInput)?
            .to_string_lossy();
        let moment = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let path = beside.with_file_name(format!(
            ".{}.overcoil-write-{}-{moment}-{}",
            name.trim_start_matches('.'),
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let staged = Self { path, kept: false };
        file.write_all(bytes)?;
        prepare(&staged.path)?;
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
        Ok(staged)
    }

    fn rename_over(self, path: &Path) -> Result<(), Unsaved> {
        fs::rename(&self.path, path)?;
        self.keep();
        sync_folder(path);
        Ok(())
    }

    /// Leaves what has the staged file's name, if anything still does.
    fn keep(mut self) {
        self.kept = true;
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::remove_file(&self.path);
        }
    }
}
