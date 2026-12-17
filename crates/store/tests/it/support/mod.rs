//! A disposable support directory per test, removed when the test ends.

use std::fs;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use overcoil_store::keys::{KeyStore, MemoryKeyStore};
use overcoil_store::open::OpenOptions;
use rusqlite::{Connection, OpenFlags};

/// The instant every test opens with: 2026-03-02T09:04:00Z, the chain fixture's clock.
pub const NOW_MS: i64 = 1_772_442_240_000;

pub const OPTIONS: OpenOptions<'static> = OpenOptions {
    product_version: "test",
    now_ms: NOW_MS,
};

/// Records `scheduling.pause_after_interrupted` as `runs` everywhere, as the chain records a
/// stricter line of the settings file, so one interrupted run pauses its schedule as it did
/// before the setting.
#[cfg(test)]
pub fn pause_after_interrupted(store: &mut overcoil_store::open::Store, runs: u64) {
    use overcoil_store::policy::{Payload, SettingChange, SettingScope};
    store
        .append(
            Payload::SettingChange(SettingChange {
                generation: None,
                key: "scheduling.pause_after_interrupted".to_owned(),
                page_id: None,
                previous: serde_json::json!(3),
                read: 1,
                scope: SettingScope::Global,
                value: serde_json::json!(runs),
            }),
            NOW_MS,
        )
        .unwrap();
}

/// A support directory, with the in-memory keychain its store's key and head live in.
pub struct TempSupport {
    pub path: PathBuf,
    pub memory: Arc<MemoryKeyStore>,
}

impl TempSupport {
    pub fn new(name: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "overcoil-store-{}-{}-{name}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self {
            path,
            memory: Arc::new(MemoryKeyStore::new()),
        }
    }

    /// The key store every open of this support directory's store is given.
    pub fn keys(&self) -> Arc<dyn KeyStore> {
        self.memory.clone()
    }

    pub fn store_dir(&self) -> PathBuf {
        self.path.join("store")
    }

    pub fn db(&self) -> PathBuf {
        self.store_dir().join("overcoil.db")
    }

    pub fn backups(&self) -> PathBuf {
        self.store_dir().join("backups")
    }

    /// The backup files present, by name, oldest first by the instant in the name, the order
    /// the store prunes in. A string sort would put `v10` before `v9`.
    pub fn backup_names(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.backups()) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort_by_key(|name| {
            let instant = name
                .strip_suffix(".db")
                .and_then(|stem| stem.rsplit_once('-'))
                .and_then(|(_, instant)| instant.parse::<i64>().ok());
            (instant, name.clone())
        });
        names
    }

    /// A second connection to the database file, for reading what the store wrote. It never
    /// writes, and it is opened without the create flag so a missing file is an error.
    pub fn raw(&self) -> Connection {
        Connection::open_with_flags(
            self.db(),
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .unwrap()
    }
}

impl Drop for TempSupport {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub mod flows;
