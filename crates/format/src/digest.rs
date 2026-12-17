//! The identifiers `spec/format/digests.md` derives from a command file: the full-file revision,
//! the executable digest, the parameter-schema digest and the saved examples folder name.

use sha2::{Digest, Sha256};

use crate::canonical::CanonicalForm;
use crate::parse::Command;

/// Lowercase hexadecimal SHA-256.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// The full-file revision: the SHA-256 of the file's bytes exactly as stored, defined for every
/// byte sequence, valid or not.
pub fn full_file_revision(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}

/// The full-file revision of bytes that arrive in pieces, for a caller that reads a file longer
/// than it holds: [`finish`](Self::finish) gives what [`full_file_revision`] gives for the
/// pieces joined in the order they were added.
#[derive(Debug, Clone, Default)]
pub struct RevisionHasher(Sha256);

impl RevisionHasher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the next piece of the file.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The revision of every piece added.
    pub fn finish(self) -> String {
        format!("{:x}", self.0.finalize())
    }
}

/// The executable digest: the SHA-256 of the command's canonical bytes
/// ([`CanonicalForm::to_bytes`]). It changes exactly when a behavior field or the Run block
/// source changes.
pub fn executable_digest(command: &Command) -> String {
    sha256_hex(&CanonicalForm::from_command(command).to_bytes())
}

/// The parameter-schema digest: the SHA-256 of the canonical form reduced to its versions and
/// its `params` ([`CanonicalForm::schema_bytes`]). It changes exactly when a parameter
/// declaration other than its `description` changes, or one is added, removed or reordered;
/// a change to anything else leaves it unchanged.
pub fn schema_digest(command: &Command) -> String {
    sha256_hex(&CanonicalForm::from_command(command).schema_bytes())
}

/// The saved examples folder name for a command file name: the stem, without its final `.md`,
/// plus `.examples`. Compared byte for byte, with no case folding or Unicode normalization. A
/// name that doesn't end in `.md`, or whose stem is empty, has no folder.
pub fn examples_folder(file_name: &str) -> Option<String> {
    let stem = file_name.strip_suffix(".md")?;
    (!stem.is_empty()).then(|| format!("{stem}.examples"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_revision_is_the_sha256_of_the_exact_bytes() {
        assert_eq!(
            full_file_revision(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            full_file_revision(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_ne!(full_file_revision(b"a\n"), full_file_revision(b"a\r\n"));
    }

    #[test]
    fn the_examples_folder_follows_the_file_name_bytes() {
        assert_eq!(examples_folder("a.md").as_deref(), Some("a.examples"));
        assert_eq!(examples_folder("a.md.md").as_deref(), Some("a.md.examples"));
        assert_eq!(examples_folder(".md"), None);
        assert_eq!(examples_folder("a.MD"), None);
        assert_eq!(examples_folder("md"), None);
    }
}
