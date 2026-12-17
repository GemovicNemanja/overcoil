//! Disposable root directories and the fixture command files the tests write into them.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use overcoil_catalogue::{Catalogue, Known, Root, Scan, ScanOptions, reconcile, scan};
use overcoil_fixtures::Manifest;

/// A disposable directory tree, removed when the test ends.
pub struct Temp {
    pub base: PathBuf,
}

impl Temp {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "overcoil-catalogue-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        Self {
            base: fs::canonicalize(&base).unwrap(),
        }
    }

    /// A root directory under the temp tree, created and registered under the name.
    pub fn root(&self, name: &str) -> Root {
        let path = self.base.join(name);
        fs::create_dir_all(&path).unwrap();
        Root {
            root_id: format!("root_{name:0>26}"),
            name: name.to_owned(),
            path,
        }
    }

    /// Writes a file, creating its parent directories.
    pub fn write(&self, path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

pub fn options() -> ScanOptions {
    ScanOptions::new()
}

/// The wall clock now, in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// Options whose clock reads an hour from now, so every file the scan reads has settled.
pub fn settled() -> ScanOptions {
    ScanOptions {
        now_ms: Some(now_ms() + 3_600_000),
        ..options()
    }
}

/// The catalogue a scan gives, as the runtime serves it.
pub fn served(scan: Scan) -> Catalogue {
    reconcile(scan, &[]).catalogue
}

/// The bytes a scan holds for the file at `path`.
pub fn bytes_of(scan: &Scan, path: &str) -> Vec<u8> {
    scan.entries
        .iter()
        .find(|entry| entry.path == path)
        .unwrap()
        .bytes
        .clone()
}

/// A rescan and a scan of the same roots agree on every root and entry.
pub fn same_as_a_scan(found: &Scan, roots: &[Root], options: &ScanOptions) {
    let full = scan(roots, options);
    assert_eq!(found.roots, full.roots);
    assert_eq!(found.entries, full.entries);
}

/// Appends `text` to the file at `path`.
pub fn append(path: &Path, text: &str) {
    let mut bytes = fs::read(path).unwrap();
    bytes.extend_from_slice(text.as_bytes());
    fs::write(path, bytes).unwrap();
}

/// The `base-command` case of `spec/format/fixtures/valid.json`.
pub fn base_command() -> Vec<u8> {
    let manifest = Manifest::load("format", "valid").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "base-command")
        .unwrap();
    manifest.input_bytes(case.input().unwrap()).unwrap()
}

/// A case of `spec/format/fixtures/valid-2.json` by name: a version 2 work command, service or
/// flow.
pub fn version_2(name: &str) -> Vec<u8> {
    let manifest = Manifest::load("format", "valid-2").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == name)
        .unwrap();
    manifest.input_bytes(case.input().unwrap()).unwrap()
}

/// The base command with another ID suffix and name.
pub fn variant(id_suffix: &str, name: &str) -> Vec<u8> {
    String::from_utf8(base_command())
        .unwrap()
        .replace(
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d",
            &format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}"),
        )
        .replace("name: base-command", &format!("name: {name}"))
        .into_bytes()
}

/// The ID a variant carries.
pub fn variant_id(id_suffix: &str) -> String {
    format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}")
}

/// Scans the roots and reconciles against nothing known.
pub fn fresh(roots: &[Root]) -> Catalogue {
    reconcile(scan(roots, &options()), &[]).catalogue
}

/// What the store would know after serving a catalogue: one row per entry.
pub fn known_from(catalogue: &Catalogue) -> Vec<Known> {
    catalogue
        .entries
        .iter()
        .map(|entry| Known {
            root_id: entry.root.root_id.clone(),
            path: entry.path.clone(),
            command_id: entry.id.clone(),
            name: entry.name.clone(),
            state: entry.state,
            full_file_revision: entry.full_file_revision.clone(),
            executable_digest: entry.executable_digest.clone(),
            schema_digest: entry.schema_digest.clone(),
            title: entry.title.clone(),
            risk: entry.risk,
            tags: entry.tags.clone(),
            diagnostics: entry.diagnostics.clone(),
            identity: entry.identity,
        })
        .collect()
}
