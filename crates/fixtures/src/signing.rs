//! A stand-in for signing a command's bundle, for tests whose platform is a fake.
//!
//! A real signature is macOS's: `codesign` writes it and the Security framework reads it. [`sign`]
//! writes a seal over a bundle's `Info.plist` and its programs where a signature's resources lie,
//! and [`verified`] answers what a caller reads from a sound signature: the identifier and a hash
//! that is the same for the same bytes, and nothing once anything the seal covers has changed. A
//! file on its own is taken as signed by whoever wrote it, with its bytes' SHA-256 as its hash.

use std::fs;
use std::io;
use std::path::Path;

use crate::sha256_hex;

/// Where a signed bundle keeps its seal, as a real one keeps its resources' hashes.
const SEAL: &str = "Contents/_CodeSignature/CodeResources";

/// Seals the bundle at `bundle` under `identifier`, in place of any earlier seal.
pub fn sign(bundle: &Path, identifier: &str) -> io::Result<()> {
    let seal = seal(bundle, identifier)?;
    let path = bundle.join(SEAL);
    fs::create_dir_all(bundle.join("Contents/_CodeSignature"))?;
    fs::write(path, seal)
}

/// The identifier, none for a file on its own, and the hash of the code at `path`, or none for
/// a bundle that was never signed or changed since, and for a file that can't be read.
pub fn verified(path: &Path) -> Option<(Option<String>, Vec<u8>)> {
    if !path.is_dir() {
        return Some((None, sha256_hex(&fs::read(path).ok()?).into_bytes()));
    }
    let held = fs::read_to_string(path.join(SEAL)).ok()?;
    let identifier = held.lines().next()?.to_owned();
    (seal(path, &identifier).ok()? == held)
        .then(|| (Some(identifier), sha256_hex(held.as_bytes()).into_bytes()))
}

fn seal(bundle: &Path, identifier: &str) -> io::Result<String> {
    let mut lines = vec![identifier.to_owned()];
    lines.push(sha256_hex(&fs::read(bundle.join("Contents/Info.plist"))?));
    let mut programs = fs::read_dir(bundle.join("Contents/MacOS"))?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<io::Result<Vec<_>>>()?;
    programs.sort();
    for program in programs {
        lines.push(sha256_hex(&fs::read(program)?));
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_seal_holds_until_the_bundle_changes_and_is_the_same_for_the_same_bytes() {
        let dir =
            std::env::temp_dir().join(format!("overcoil-fixtures-signing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for name in ["One.app", "Two.app"] {
            let bundle = dir.join(name);
            fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
            fs::write(bundle.join("Contents/Info.plist"), "plist").unwrap();
            fs::write(bundle.join("Contents/MacOS/tool"), "tool").unwrap();
            assert_eq!(verified(&bundle), None, "never signed");
            sign(&bundle, "dev.example.tool").unwrap();
        }
        let one = verified(&dir.join("One.app")).unwrap();
        assert_eq!(one.0.as_deref(), Some("dev.example.tool"));
        assert_eq!(verified(&dir.join("Two.app")).unwrap(), one);
        fs::write(dir.join("One.app/Contents/MacOS/tool"), "other").unwrap();
        assert_eq!(verified(&dir.join("One.app")), None);
        fs::write(dir.join("Two.app/Contents/Info.plist"), "other").unwrap();
        assert_eq!(verified(&dir.join("Two.app")), None);
        let tool = dir.join("One.app/Contents/MacOS/tool");
        assert_eq!(
            verified(&tool),
            Some((None, sha256_hex(b"other").into_bytes()))
        );
        assert_eq!(verified(&dir.join("missing")), None);
        assert!(sign(&dir.join("missing.app"), "dev.example.tool").is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}
