//! The embedding phase (`scripts/embed-executables.sh`) against a disposable bundle: the
//! executables it places are fakes that report the workspace version, the Stream Deck plugin's
//! installer is a zip holding only its manifest, the third-party notices, the license and its
//! notice are stand-in files, and `plutil`, which stamps the app's property list, is a fake earlier
//! on `PATH`, so the tests run on Linux as on macOS. Building a real bundle is `make app`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod bundle {
    use super::*;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// The icon file the app's `AppIcon.icon` compiles into its Resources.
    pub const ICON: &str = "Resources/AppIcon.icns";

    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn executable(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        overcoil_fixtures::executable::write(path, text, 0o755).unwrap();
    }

    pub fn repository_notices() -> PathBuf {
        repo_root().join("THIRD_PARTY_NOTICES.md")
    }

    /// The files the bundle carries under `Resources` with the repository's of the same name: the
    /// license Overcoil is under and its notice.
    pub const LEGAL: [&str; 2] = ["LICENSE.md", "NOTICE"];

    /// A bundle's Contents directory as Xcode leaves it before the embedding phase, beside a
    /// cargo target directory of fake executables, the plugin's installer, the third-party
    /// notices, the license and its notice, removed when dropped.
    pub struct Bundle {
        dir: PathBuf,
        pub contents: PathBuf,
        target: PathBuf,
        fakes: PathBuf,
        pub installer: PathBuf,
        pub notices: PathBuf,
        /// The stand-ins for `LEGAL`, in its order.
        pub legal: [PathBuf; 2],
    }

    /// Writes an installer at `path` whose manifest names `version`, zipped as the pack script
    /// zips it, with the plugin's folder at its root.
    pub fn installer(path: &Path, version: &str) {
        let staging = path.with_extension("staging");
        let folder = staging.join("dev.overcoil.streamdeck.sdPlugin");
        fs::create_dir_all(&folder).unwrap();
        fs::write(
            folder.join("manifest.json"),
            format!(
                "{{\n  \"UUID\": \"dev.overcoil.streamdeck\",\n  \"Version\": \"{version}\"\n}}\n"
            ),
        )
        .unwrap();
        let _ = fs::remove_file(path);
        let zipped = Command::new("zip")
            .current_dir(&staging)
            .args(["-q", "-X", "-r"])
            .arg(path)
            .arg("dev.overcoil.streamdeck.sdPlugin")
            .status()
            .unwrap();
        assert!(zipped.success());
        fs::remove_dir_all(&staging).unwrap();
    }

    impl Bundle {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-embedding-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            let contents = dir.join("Overcoil.app/Contents");
            let target = dir.join("target");
            let fakes = dir.join("fakes");
            fs::create_dir_all(contents.join("Resources")).unwrap();
            fs::write(contents.join("Info.plist"), "<plist/>\n").unwrap();
            for name in ["overcoil-runtime", "overcoil"] {
                executable(
                    &target.join(name),
                    &format!("#!/bin/sh\necho \"{name} {}\"\n", env!("CARGO_PKG_VERSION")),
                );
            }
            executable(&fakes.join("plutil"), "#!/bin/sh\nexit 0\n");
            let installer_path = dir.join("Overcoil.streamDeckPlugin");
            installer(&installer_path, &format!("{}.0", env!("CARGO_PKG_VERSION")));
            let notices = dir.join("THIRD_PARTY_NOTICES.md");
            fs::write(&notices, "the third-party notices\n").unwrap();
            let legal = LEGAL.map(|name| {
                let path = dir.join(name);
                fs::write(&path, format!("the stand-in {name}\n")).unwrap();
                path
            });
            Self {
                dir,
                contents,
                target,
                fakes,
                installer: installer_path,
                notices,
                legal,
            }
        }

        pub fn embed(&self) -> Output {
            self.run(Some(&self.notices))
        }

        /// Embeds with the notices, the license and its notice the script takes when none is
        /// given: the repository's own.
        pub fn embed_with_the_repository_notices(&self) -> Output {
            self.run(None)
        }

        fn run(&self, notices: Option<&Path>) -> Output {
            let path = std::env::var("PATH").unwrap_or_default();
            let mut command = Command::new(repo_root().join("scripts/embed-executables.sh"));
            command
                .arg(&self.contents)
                .arg(&self.target)
                .arg(&self.installer);
            if let Some(notices) = notices {
                command.arg(notices).args(&self.legal);
            }
            command
                .env_remove("CONFIGURATION")
                .env("PATH", format!("{}:{path}", self.fakes.display()))
                .output()
                .unwrap()
        }

        pub fn helper(&self) -> PathBuf {
            self.contents
                .join("Library/LoginItems/OvercoilRuntime.app/Contents")
        }
    }

    impl Drop for Bundle {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

use bundle::{Bundle, ICON, LEGAL, installer, repo_root, repository_notices};

#[test]
fn the_runtime_helper_carries_the_app_icon() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();

    let output = bundle.embed();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(bundle.helper().join(ICON)).unwrap(),
        b"the app icon",
        "the helper carries the app's icon file"
    );
    let plist = fs::read_to_string(bundle.helper().join("Info.plist")).unwrap();
    assert!(
        plist.contains("<key>CFBundleIconFile</key><string>AppIcon</string>"),
        "the helper's property list names the icon: {plist}"
    );
}

/// Neither Overcoil.app nor its runtime helper ever takes a Dock tile: the app is a menu bar
/// accessory from the moment macOS starts it (`LSUIElement`), and the helper a background agent
/// (`LSBackgroundOnly`).
#[test]
fn neither_the_app_nor_the_helper_shows_in_the_dock() {
    let source = fs::read_to_string(repo_root().join("apps/macos/Overcoil/Info.plist")).unwrap();
    let compact: String = source.split_whitespace().collect();
    assert!(
        compact.contains("<key>LSUIElement</key><true/>"),
        "the app's property list makes it an accessory: {source}"
    );
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plist = fs::read_to_string(bundle.helper().join("Info.plist")).unwrap();
    assert!(
        plist.contains("<key>LSBackgroundOnly</key><true/>"),
        "the helper's property list keeps it out of the Dock: {plist}"
    );
}

#[test]
fn a_bundle_without_the_app_icon_is_refused() {
    let bundle = Bundle::new();

    let output = bundle.embed();

    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("AppIcon.icns is missing"),
        "the refusal names the icon: {stderr}"
    );
    assert!(
        !bundle.helper().exists(),
        "nothing is embedded in a bundle without its icon"
    );
}

/// The plugin's installer goes to the bundle's resources, and only the bundle's own version
/// (`spec/export/stream-deck.md`, the plugin).
#[test]
fn the_bundle_carries_the_stream_deck_plugin_of_its_own_version() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();

    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(bundle.contents.join("Resources/Overcoil.streamDeckPlugin")).unwrap(),
        fs::read(&bundle.installer).unwrap()
    );

    for version in ["0.0.1.0", ""] {
        let bundle = Bundle::new();
        fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
        installer(&bundle.installer, version);
        let output = bundle.embed();
        assert!(!output.status.success(), "{version:?}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("pack-stream-deck.sh again"), "{stderr}");
        assert!(!bundle.helper().exists(), "nothing is embedded");
    }

    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    fs::remove_file(&bundle.installer).unwrap();
    let output = bundle.embed();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Overcoil.streamDeckPlugin is missing"),
        "{stderr}"
    );
}

/// The licenses of the work the app carries ask for their notices in every copy, so the bundle
/// carries the repository's `THIRD_PARTY_NOTICES.md`, and a build without it is refused.
#[test]
fn the_bundle_carries_the_third_party_notices() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();

    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(bundle.contents.join("Resources/THIRD_PARTY_NOTICES.md")).unwrap(),
        fs::read(&bundle.notices).unwrap()
    );

    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    fs::remove_file(&bundle.notices).unwrap();
    let output = bundle.embed();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("THIRD_PARTY_NOTICES.md is missing"),
        "the refusal names the notices: {stderr}"
    );
    assert!(!bundle.helper().exists(), "nothing is embedded");
    assert!(
        !bundle
            .contents
            .join("Resources/THIRD_PARTY_NOTICES.md")
            .exists()
    );
}

/// Without a notices file named, the embedding phase takes the repository's own, which is how
/// `make app` and `make release` run it.
#[test]
fn the_bundle_carries_the_repository_notices_by_default() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();

    let output = bundle.embed_with_the_repository_notices();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read(bundle.contents.join("Resources/THIRD_PARTY_NOTICES.md")).unwrap(),
        fs::read(repository_notices()).unwrap()
    );
    for name in LEGAL {
        assert_eq!(
            fs::read(bundle.contents.join("Resources").join(name)).unwrap(),
            fs::read(repo_root().join(name)).unwrap(),
            "{name}"
        );
    }
}

/// Apache 2.0 asks every copy to carry the license and its notice, so the bundle carries the
/// repository's `LICENSE.md` and `NOTICE`, and a build without either is refused.
#[test]
fn the_bundle_carries_the_license_and_its_notice() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    for (name, stand_in) in LEGAL.iter().zip(&bundle.legal) {
        assert_eq!(
            fs::read(bundle.contents.join("Resources").join(name)).unwrap(),
            fs::read(stand_in).unwrap(),
            "{name}"
        );
    }

    for (missing, name) in LEGAL.iter().enumerate() {
        let bundle = Bundle::new();
        fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
        fs::remove_file(&bundle.legal[missing]).unwrap();
        let output = bundle.embed();
        assert!(!output.status.success(), "{name}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains(&format!("{name} is missing")),
            "the refusal names {name}: {stderr}"
        );
        assert!(
            !bundle.helper().exists(),
            "nothing is embedded without {name}"
        );
        for carried in LEGAL {
            assert!(
                !bundle.contents.join("Resources").join(carried).exists(),
                "{carried} without {name}"
            );
        }
    }
}

/// The updater's scripts travel sealed in the bundle (decision 0046): the check the runtime
/// starts, the update the app starts with the checks it shares and the team they check, and the
/// release key.
#[test]
fn the_bundle_carries_the_updaters_scripts() {
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let update = bundle.contents.join("Resources/update");
    let mut names: Vec<String> = fs::read_dir(&update)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "auto-update.sh",
            "bundle-checks.sh",
            "release-signers",
            "signing-team",
            "update.sh"
        ]
    );
    for script in &names {
        assert_eq!(
            fs::read(update.join(script)).unwrap(),
            fs::read(repo_root().join("scripts").join(script)).unwrap(),
            "{script}"
        );
    }
}

/// Every copy carries the uninstall at `Contents/Resources/uninstall.sh`, executable and as the
/// repository holds it, so a copy installed without a release folder can be uninstalled.
#[test]
fn the_bundle_carries_the_uninstall() {
    use std::os::unix::fs::PermissionsExt;
    let bundle = Bundle::new();
    fs::write(bundle.contents.join(ICON), b"the app icon").unwrap();
    let output = bundle.embed();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let uninstall = bundle.contents.join("Resources/uninstall.sh");
    assert_eq!(
        fs::read(&uninstall).unwrap(),
        fs::read(repo_root().join("scripts/uninstall.sh")).unwrap()
    );
    assert_eq!(
        fs::metadata(&uninstall).unwrap().permissions().mode() & 0o777,
        0o755
    );
}
