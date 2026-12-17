//! What the app reads of Stream Deck (`spec/export/stream-deck.md`, installing; decision 0026):
//! whether the Stream Deck app is on this Mac, and the `Version` in the `manifest.json` of the
//! Overcoil plugin Stream Deck installed. It reads through [`HostFiles`], starts nothing and never
//! writes Stream Deck's folders.

use std::path::{Path, PathBuf};

use crate::core::StreamDeckFound;
use crate::hosts::HostFiles;

/// The plugin's UUID, which names its folder among Stream Deck's plugins.
pub const PLUGIN_UUID: &str = "dev.overcoil.streamdeck";

/// The Stream Deck app's bundle name, where the Mac installs apps.
pub const APP_BUNDLE: &str = "Elgato Stream Deck.app";

/// Where the Stream Deck app's property list is when it is installed: the Mac's applications
/// folder, then the person's own.
pub fn app_candidates(home: &Path) -> Vec<PathBuf> {
    [PathBuf::from("/Applications"), home.join("Applications")]
        .into_iter()
        .map(|folder| folder.join(APP_BUNDLE).join("Contents").join("Info.plist"))
        .collect()
}

/// The installed plugin's manifest: `<UUID>.sdPlugin` in Stream Deck's plugins folder.
pub fn plugin_manifest(home: &Path) -> PathBuf {
    home.join("Library")
        .join("Application Support")
        .join("com.elgato.StreamDeck")
        .join("Plugins")
        .join(format!("{PLUGIN_UUID}.sdPlugin"))
        .join("manifest.json")
}

/// The `Version` a manifest's text names, when it is a JSON object with a string `Version`.
fn manifest_version(text: &str) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_str(text).ok()?;
    manifest.get("Version")?.as_str().map(str::to_owned)
}

/// What Stream Deck holds under the login home.
pub fn detect(files: &dyn HostFiles, home: &Path) -> StreamDeckFound {
    StreamDeckFound {
        app_installed: app_candidates(home)
            .iter()
            .any(|candidate| files.is_file(candidate)),
        plugin_version: files
            .read(&plugin_manifest(home))
            .as_deref()
            .and_then(manifest_version),
    }
}
