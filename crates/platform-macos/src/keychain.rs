//! Generic-password items in a keychain, for the chain key and head of `spec/policy/chain.md` and
//! each secret slot's value (`spec/storage/layout.md`, the keychain), through the keychain API
//! and never the `security` tool, so the item's access control list and partition list name the
//! signed process that created it (`spec/decisions/0003-pin-the-designated-requirement-to-the-team.md`).
//!
//! Every call runs with user interaction disallowed for the rest of the process's life, so a
//! lookup the access control list would answer with a dialog fails with `errSecAuthFailed` or
//! `errSecInteractionNotAllowed` instead of waiting for a person
//! (`spec/decisions/0005-verify-approval-peers-from-the-audit-token.md`,
//! `spec/policy/gates.md`). The runtime implements its key-store interface over [`Keychain`].
//!
//! [`Keychain::delete_all`] removes every item filed under a service, for the uninstall's
//! `--remove-data` (`spec/storage/layout.md`, uninstalling). It finds the items by reference and
//! never reads their bytes, so the access control list's entry for reading them is not what
//! decides whether they go.
//!
//! [`Keychain::write`] and [`Keychain::delete`] reach an item this process can't read the same
//! way: one an earlier build under another designated requirement created answers a read with
//! `errSecAuthFailed` or `errSecInteractionNotAllowed`, so it is found by reference and deleted
//! without being read, and a write then creates the new item in its place
//! (`spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md`). A keychain that
//! refuses the deletion, as a locked one does, keeps the item, and the call answers the refusal.
//!
//! [`DisposableKeychain`] is a keychain file a `macos` test creates in a temporary directory and
//! deletes when it is dropped, so no test touches the login keychain.

use std::fmt;
use std::path::{Path, PathBuf};

use core_foundation::base::TCFType;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
use security_framework::os::macos::keychain::{CreateOptions, KeychainSettings, SecKeychain};
use security_framework::os::macos::passwords::find_generic_password;

/// The service the runtime files the chain key and head under; each item's account is the
/// store's name for it.
pub const CHAIN_KEYCHAIN_SERVICE: &str = "dev.overcoil.policy-chain";

/// The service the runtime files secret slots under; each item's account is the slot's name.
pub const SECRET_KEYCHAIN_SERVICE: &str = "dev.overcoil.secret-slots";

/// `errSecItemNotFound`: the item does not exist.
pub const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;
/// `errSecAuthFailed`: the access control list does not name the caller.
pub const ERR_SEC_AUTH_FAILED: i32 = -25293;
/// `errSecInteractionNotAllowed`: the lookup would have needed a person.
pub const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;
/// `errSecNoSuchKeychain`: the keychain does not exist.
pub const ERR_SEC_NO_SUCH_KEYCHAIN: i32 = -25294;
/// `errSecInvalidKeychain`: the keychain is not valid.
pub const ERR_SEC_INVALID_KEYCHAIN: i32 = -25295;
/// `errSecInvalidItemRef`: a search answered with something that is not a keychain item.
pub const ERR_SEC_INVALID_ITEM_REF: i32 = -25304;

/// A keychain call that failed, with the Security framework's status code. The runtime records
/// the code; nothing here interprets it beyond "not found".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeychainError(pub i32);

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "keychain status {}", self.0)
    }
}

impl std::error::Error for KeychainError {}

impl From<security_framework::base::Error> for KeychainError {
    fn from(error: security_framework::base::Error) -> Self {
        Self(error.code())
    }
}

/// Turns every keychain dialog into an error for the rest of the process's life. The framework
/// hands back a guard that allows interaction again when dropped; it is kept for good.
pub fn disallow_interaction() -> Result<(), KeychainError> {
    std::mem::forget(SecKeychain::disable_user_interaction()?);
    Ok(())
}

/// One keychain and the service name its items are filed under; an item's account name says
/// which item it is.
pub struct Keychain {
    keychain: SecKeychain,
    service: String,
}

impl fmt::Debug for Keychain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keychain")
            .field("service", &self.service)
            .finish()
    }
}

impl Keychain {
    /// The user's default keychain, which is the login keychain.
    pub fn default_keychain(service: &str) -> Result<Self, KeychainError> {
        disallow_interaction()?;
        Ok(Self {
            keychain: SecKeychain::default()?,
            service: service.to_owned(),
        })
    }

    /// The keychain file at `path`, which must exist.
    pub fn at_path(path: &Path, service: &str) -> Result<Self, KeychainError> {
        disallow_interaction()?;
        if !path.is_file() {
            return Err(KeychainError(ERR_SEC_ITEM_NOT_FOUND));
        }
        Ok(Self {
            keychain: SecKeychain::open(path)?,
            service: service.to_owned(),
        })
    }

    /// The item's bytes, or none when it does not exist. Every other failure is an error,
    /// including a lookup that would have needed a person.
    pub fn read(&self, account: &str) -> Result<Option<Vec<u8>>, KeychainError> {
        disallow_interaction()?;
        match find_generic_password(
            Some(std::slice::from_ref(&self.keychain)),
            &self.service,
            account,
        ) {
            Ok((password, _item)) => Ok(Some(password.to_vec())),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// Creates the item, or replaces the bytes of the one that exists. An item this process
    /// can't read is deleted by reference first and created again; when the keychain refuses
    /// that deletion, the refusal is the answer and the item stays.
    pub fn write(&self, account: &str, bytes: &[u8]) -> Result<(), KeychainError> {
        disallow_interaction()?;
        match find_generic_password(
            Some(std::slice::from_ref(&self.keychain)),
            &self.service,
            account,
        ) {
            Ok((_, mut item)) => Ok(item.set_password(bytes)?),
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => Ok(self
                .keychain
                .add_generic_password(&self.service, account, bytes)?),
            Err(_) => {
                self.delete_unread(account)?;
                Ok(self
                    .keychain
                    .add_generic_password(&self.service, account, bytes)?)
            }
        }
    }

    /// Deletes the item when it exists, without reading it, so an item this process can't read
    /// goes too.
    pub fn delete(&self, account: &str) -> Result<(), KeychainError> {
        disallow_interaction()?;
        self.delete_unread(account)
    }

    /// Deletes every item filed under the service and `account`, found by reference without
    /// their bytes. The first deletion the keychain refuses ends the call with its status.
    #[expect(
        unsafe_code,
        reason = "the security-framework crate's SecKeychainItem::delete discards the status"
    )]
    fn delete_unread(&self, account: &str) -> Result<(), KeychainError> {
        let found = match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .keychains(std::slice::from_ref(&self.keychain))
            .service(&self.service)
            .account(account)
            .load_refs(true)
            .limit(Limit::All)
            .search()
        {
            Ok(found) => found,
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        for result in found {
            let SearchResult::Ref(Reference::KeychainItem(item)) = result else {
                return Err(KeychainError(ERR_SEC_INVALID_ITEM_REF));
            };
            // SAFETY: `item` holds a reference to the keychain item for the whole call, which
            // removes the item from its keychain and leaves the reference for `item` to release.
            let status = unsafe { SecKeychainItemDelete(item.as_concrete_TypeRef().cast()) };
            if status != 0 {
                return Err(KeychainError(status));
            }
        }
        Ok(())
    }

    /// Deletes every item filed under the service and answers how many it deleted. The items
    /// are found by reference, without their bytes. The first item that can't be deleted stops
    /// the call with its status; the items deleted before it stay deleted, and a second call
    /// takes up the rest.
    #[expect(
        unsafe_code,
        reason = "the security-framework crate's SecKeychainItem::delete discards the status"
    )]
    pub fn delete_all(&self) -> Result<usize, KeychainError> {
        disallow_interaction()?;
        let found = match ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .keychains(std::slice::from_ref(&self.keychain))
            .service(&self.service)
            .load_refs(true)
            .limit(Limit::All)
            .search()
        {
            Ok(found) => found,
            Err(error) if error.code() == ERR_SEC_ITEM_NOT_FOUND => return Ok(0),
            Err(error) => return Err(error.into()),
        };
        let mut deleted = 0;
        for result in found {
            let SearchResult::Ref(Reference::KeychainItem(item)) = result else {
                return Err(KeychainError(ERR_SEC_INVALID_ITEM_REF));
            };
            // SAFETY: `item` holds a reference to the keychain item for the whole call, which
            // removes the item from its keychain and leaves the reference for `item` to release.
            let status = unsafe { SecKeychainItemDelete(item.as_concrete_TypeRef().cast()) };
            if status != 0 {
                return Err(KeychainError(status));
            }
            deleted += 1;
        }
        Ok(deleted)
    }
}

#[expect(
    unsafe_code,
    reason = "SecKeychainDelete and a SecKeychainItemDelete that reports its status have no binding in the security-framework crate"
)]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn SecKeychainDelete(keychain: *mut std::ffi::c_void) -> i32;
    fn SecKeychainItemDelete(item: *mut std::ffi::c_void) -> i32;
}

/// A keychain file in a directory a test owns, created unlocked with a password nobody types
/// and no dialog, and deleted when dropped: removed from the search list and from the disk.
pub struct DisposableKeychain {
    keychain: Option<SecKeychain>,
    path: PathBuf,
}

impl DisposableKeychain {
    /// Creates `overcoil-test.keychain` in `directory`.
    pub fn create(directory: &Path) -> Result<Self, KeychainError> {
        disallow_interaction()?;
        let path = directory.join("overcoil-test.keychain");
        let mut keychain = CreateOptions::new()
            .password("overcoil-disposable")
            .prompt_user(false)
            .create(&path)?;
        let mut settings = KeychainSettings::new();
        settings.set_lock_on_sleep(false);
        settings.set_lock_interval(None);
        keychain.set_settings(&settings)?;
        Ok(Self {
            keychain: Some(keychain),
            path,
        })
    }

    /// The keychain file's path, which the runtime's debug `--keychain` option takes.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The keychain, filed under `service`.
    pub fn open(&self, service: &str) -> Result<Keychain, KeychainError> {
        Keychain::at_path(&self.path, service)
    }
}

impl Drop for DisposableKeychain {
    #[expect(
        unsafe_code,
        reason = "SecKeychainDelete has no binding in the security-framework crate"
    )]
    fn drop(&mut self) {
        if let Some(keychain) = self.keychain.take() {
            // SAFETY: the reference is live for the duration of the call, which deletes the file
            // and drops it from the search list; the wrapper releases its reference afterwards.
            let _ = unsafe { SecKeychainDelete(keychain.as_concrete_TypeRef().cast()) };
        }
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_reported_as_a_number() {
        assert_eq!(
            KeychainError(ERR_SEC_AUTH_FAILED).to_string(),
            "keychain status -25293"
        );
    }

    /// Creates and deletes its own keychain file; never the login keychain.
    #[cfg(target_os = "macos")]
    mod macos {
        use super::*;

        #[test]
        #[ignore = "creates a keychain file in a temporary directory; run with make test-macos"]
        fn items_round_trip_in_a_disposable_keychain_without_a_dialog() {
            let directory =
                std::env::temp_dir().join(format!("overcoil-keychain-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let disposable = DisposableKeychain::create(&directory).unwrap();
            let keychain = disposable.open("dev.overcoil.test").unwrap();
            assert_eq!(keychain.read("key").unwrap(), None);
            keychain.write("key", &[7; 32]).unwrap();
            assert_eq!(keychain.read("key").unwrap(), Some(vec![7; 32]));
            keychain.write("key", &[8; 32]).unwrap();
            assert_eq!(keychain.read("key").unwrap(), Some(vec![8; 32]));
            keychain.delete("key").unwrap();
            assert_eq!(keychain.read("key").unwrap(), None);
            let path = disposable.path().to_path_buf();
            drop(keychain);
            drop(disposable);
            assert!(!path.exists());
            let _ = std::fs::remove_dir_all(&directory);
        }

        /// An item whose access control list trusts no application, as one an earlier build
        /// under another designated requirement created looks to this process: reading it fails,
        /// and a write replaces it and a delete removes it without reading it.
        #[test]
        #[ignore = "creates a keychain file in a temporary directory; run with make test-macos"]
        fn an_item_this_process_cant_read_is_replaced_and_deleted() {
            let directory = std::env::temp_dir().join(format!(
                "overcoil-keychain-unreadable-{}",
                std::process::id()
            ));
            std::fs::create_dir_all(&directory).unwrap();
            let disposable = DisposableKeychain::create(&directory).unwrap();
            let keychain = disposable.open("dev.overcoil.test-unreadable").unwrap();
            let add_unreadable = |account: &str| {
                // `-T ""` trusts no application, so every read would ask a person.
                let status = std::process::Command::new("/usr/bin/security")
                    .args(["add-generic-password", "-s", "dev.overcoil.test-unreadable"])
                    .args(["-a", account, "-w", "fake-unreadable", "-T", ""])
                    .arg(disposable.path())
                    .status()
                    .unwrap();
                assert!(status.success(), "{status}");
            };
            add_unreadable("key");
            assert!(keychain.read("key").is_err(), "the item can't be read");
            keychain.write("key", &[9; 32]).unwrap();
            assert_eq!(keychain.read("key").unwrap(), Some(vec![9; 32]));
            add_unreadable("head");
            assert!(keychain.read("head").is_err(), "the item can't be read");
            keychain.delete("head").unwrap();
            assert_eq!(keychain.read("head").unwrap(), None);
            keychain.delete("head").unwrap();
            drop((keychain, disposable));
            let _ = std::fs::remove_dir_all(&directory);
        }

        #[test]
        #[ignore = "creates a keychain file in a temporary directory; run with make test-macos"]
        fn every_item_of_one_service_is_deleted_and_no_other() {
            let directory =
                std::env::temp_dir().join(format!("overcoil-keychain-all-{}", std::process::id()));
            std::fs::create_dir_all(&directory).unwrap();
            let disposable = DisposableKeychain::create(&directory).unwrap();
            let removed = disposable.open("dev.overcoil.test-removed").unwrap();
            let kept = disposable.open("dev.overcoil.test-kept").unwrap();
            assert_eq!(removed.delete_all().unwrap(), 0, "nothing to delete");
            for account in ["key", "head", "slot"] {
                removed.write(account, b"fake").unwrap();
            }
            kept.write("key", b"other").unwrap();
            assert_eq!(removed.delete_all().unwrap(), 3);
            for account in ["key", "head", "slot"] {
                assert_eq!(removed.read(account).unwrap(), None);
            }
            assert_eq!(kept.read("key").unwrap(), Some(b"other".to_vec()));
            assert_eq!(removed.delete_all().unwrap(), 0, "a second call finds none");
            drop((removed, kept, disposable));
            let _ = std::fs::remove_dir_all(&directory);
        }
    }
}
