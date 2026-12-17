//! The credential file, read with the refusals `spec/protocol/principals.md` states: a symbolic
//! link, anything but a regular file owned by the client's user, or a file that grants any
//! permission to group or others is `client_not_enrolled` with reason `credential_untrusted`.
//!
//! The app also writes one: Raycast's, for the enrollment it begins on Raycast's behalf
//! (`spec/protocol/principals.md`, connecting Raycast in the app). It draws the key with
//! [`ClientKey::draw`], writes the file with [`write_credential`] as every client writes its own,
//! and deletes it with [`remove_credential`] when the enrollment it began is not approved.

use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};

use super::base64;

/// A client's 32-byte key on its way from the random source to the one frame that sends it and
/// the one file that keeps it. It is never serialized, `Debug` withholds it, and dropping it
/// overwrites its bytes.
pub struct ClientKey([u8; 32]);

impl ClientKey {
    /// 32 bytes from the operating system's cryptographically secure source.
    pub fn draw() -> io::Result<Self> {
        let mut bytes = [0u8; 32];
        fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        Ok(Self(bytes))
    }

    /// The key in base64url, the form `client.enroll.begin` and the credential file carry.
    pub fn encoded(&self) -> String {
        base64::encode_url(&self.0)
    }
}

impl fmt::Debug for ClientKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClientKey(..)")
    }
}

impl Drop for ClientKey {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

/// Whether `name` can name a credential file: a principal name, so it never leaves the folder.
fn is_file_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Writes `<clients>/<name>.json` as `spec/protocol/principals.md` requires of a client: the
/// folder with mode 0700 when it is created, the file with mode 0600, through a temporary file in
/// the same folder renamed into place, replacing a file of that name. A folder that is a
/// symbolic link or not a folder is refused and nothing is written. The key is never logged, and
/// an error never carries it.
pub fn write_credential(clients: &Path, credential: &Credential) -> io::Result<()> {
    if !is_file_name(&credential.name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a credential is named by a principal name",
        ));
    }
    match fs::symlink_metadata(clients) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} is not a folder",
                clients.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new().mode(0o700).create(clients)?;
        }
        Err(error) => return Err(error),
    }
    let file = clients.join(format!("{}.json", credential.name));
    let temporary = clients.join(format!(".{}.json.tmp", credential.name));
    let _ = fs::remove_file(&temporary);
    let bytes = serde_json::to_vec_pretty(credential)
        .map_err(|_| io::Error::other("the credential does not serialize"))?;
    let written = (|| {
        let mut handle = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        handle.write_all(&bytes)?;
        handle.sync_all()?;
        fs::rename(&temporary, &file)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

/// Deletes `<clients>/<name>.json` when it is a regular file holding the credential of
/// `principal_id`, as a client does once its enrollment was rejected or expired. A file naming
/// another principal, a symbolic link or anything unreadable stays.
pub fn remove_credential(clients: &Path, name: &str, principal_id: &str) {
    if !is_file_name(name) {
        return;
    }
    let path = clients.join(format!("{name}.json"));
    let regular = fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_file());
    if !regular {
        return;
    }
    let names_it = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Credential>(&bytes).ok())
        .is_some_and(|credential| credential.principal_id == principal_id);
    if names_it {
        let _ = fs::remove_file(&path);
    }
}

/// Why a credential file can't be used. The key never appears in any variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialError {
    /// The file doesn't exist.
    Missing { path: PathBuf },
    /// The file can't be read.
    Unreadable { path: PathBuf, reason: String },
    /// The path is a symbolic link, isn't a regular file owned by this user, or is readable by
    /// group or others. Reported with reason `credential_untrusted`.
    Untrusted { path: PathBuf },
    /// The content isn't a credential of the version this crate reads.
    Malformed { path: PathBuf, reason: String },
}

impl CredentialError {
    /// The `details.reason` a surface reports, when the registry names one.
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::Untrusted { .. } => Some("credential_untrusted"),
            _ => None,
        }
    }
}

impl fmt::Display for CredentialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { path } => write!(f, "no credential at {}", path.display()),
            Self::Unreadable { path, reason } => {
                write!(f, "cannot read {}: {reason}", path.display())
            }
            Self::Untrusted { path } => write!(f, "{} is not trusted", path.display()),
            Self::Malformed { path, reason } => {
                write!(f, "{} is not a credential: {reason}", path.display())
            }
        }
    }
}

impl std::error::Error for CredentialError {}

/// Reads and checks `path`. `uid` is the client's own user ID, which the platform adapter
/// supplies; the file must be owned by it.
pub fn load_credential(path: &Path, uid: u32) -> Result<Credential, CredentialError> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(CredentialError::Missing {
                path: path.to_owned(),
            });
        }
        Err(error) => {
            return Err(CredentialError::Unreadable {
                path: path.to_owned(),
                reason: error.to_string(),
            });
        }
    };
    let trusted = metadata.file_type().is_file()
        && metadata.uid() == uid
        && metadata.permissions().mode() & 0o077 == 0;
    if !trusted {
        return Err(CredentialError::Untrusted {
            path: path.to_owned(),
        });
    }
    let bytes = fs::read(path).map_err(|error| CredentialError::Unreadable {
        path: path.to_owned(),
        reason: error.to_string(),
    })?;
    let credential: Credential =
        serde_json::from_slice(&bytes).map_err(|error| CredentialError::Malformed {
            path: path.to_owned(),
            reason: error.to_string(),
        })?;
    if credential.overcoil_credential != CREDENTIAL_VERSION {
        return Err(CredentialError::Malformed {
            path: path.to_owned(),
            reason: format!(
                "overcoil_credential is {}, not {CREDENTIAL_VERSION}",
                credential.overcoil_credential
            ),
        });
    }
    Ok(credential)
}
