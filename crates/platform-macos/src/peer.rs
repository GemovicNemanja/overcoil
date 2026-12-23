//! The approval endpoint's peer check: the process behind a connection, identified by the
//! audit token the kernel keeps for it, judged against a requirement built from the runtime's
//! own team and the app's expected identifier
//! (`spec/decisions/0005-verify-approval-peers-from-the-audit-token.md`).
//!
//! Nothing the peer says is trusted. The audit token comes from `getsockopt(LOCAL_PEERTOKEN)`,
//! the code object from `SecCodeCopyGuestWithAttributes`, and the verdict from the dynamic
//! check of the running image plus the static check of the code on disk with nested code and
//! resources. The generation counter inside the token changes when a process ID is reused, so
//! comparing tokens says whether the same process still holds the connection.

use std::ffi::c_void;
use std::fmt;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::path::Path;

use core_foundation::base::{CFType, TCFType};
use core_foundation::data::CFData;
use core_foundation::dictionary::CFDictionary;
use core_foundation::string::CFString;
use core_foundation::url::CFURL;
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement, SecStaticCode,
};

const KSEC_CS_SIGNING_INFORMATION: u32 = 1 << 1;

#[expect(
    unsafe_code,
    reason = "the Security framework's signing-information calls have no binding in the crates used"
)]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecCodeInfoIdentifier: *const c_void;
    static kSecCodeInfoTeamIdentifier: *const c_void;
    static kSecCodeInfoUnique: *const c_void;
    fn SecCodeCopyStaticCode(code: *const c_void, flags: u32, out: *mut *mut c_void) -> i32;
    fn SecCodeCopySigningInformation(code: *const c_void, flags: u32, out: *mut *mut c_void)
    -> i32;
}

/// The kernel's identity for the peer process: user, process ID and the generation counter
/// that changes when the ID is reused.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AuditToken {
    val: [u32; 8],
}

impl AuditToken {
    pub fn euid(&self) -> u32 {
        self.val[1]
    }

    pub fn pid(&self) -> u32 {
        self.val[5]
    }

    pub fn pidversion(&self) -> u32 {
        self.val[7]
    }

    /// The token's 32 bytes, as the code-signing subsystem takes them.
    pub fn bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.val) {
            *chunk = word.to_ne_bytes();
        }
        out
    }
}

/// The audit token of the process at the other end of a connected socket.
#[expect(
    unsafe_code,
    reason = "getsockopt LOCAL_PEERTOKEN is a C library call with no standard library equivalent"
)]
pub fn peer_audit_token(socket: BorrowedFd<'_>) -> io::Result<AuditToken> {
    let mut token = AuditToken { val: [0; 8] };
    let mut length = u32::try_from(std::mem::size_of::<AuditToken>()).unwrap_or(32);
    // SAFETY: the buffer is exactly the size the kernel writes for LOCAL_PEERTOKEN, the length
    // pointer describes it, and the descriptor is borrowed for the call.
    let rc = unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERTOKEN,
            (&raw mut token).cast::<c_void>(),
            &raw mut length,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(token)
}

/// What a code signature says about itself: its identifier and team, when it has them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SigningInfo {
    pub identifier: Option<String>,
    pub team: Option<String>,
}

#[expect(
    unsafe_code,
    reason = "the framework's constant keys are read as raw pointers under the get rule"
)]
fn dictionary_string(dict: &CFDictionary<CFString, CFType>, key: *const c_void) -> Option<String> {
    // SAFETY: the key is one of the framework's exported constant strings, which live for the
    // whole process, so wrapping it under the get rule neither frees nor leaks it.
    let key = unsafe { CFString::wrap_under_get_rule(key.cast()) };
    dict.find(&key)
        .and_then(|value| value.downcast::<CFString>())
        .map(|s| s.to_string())
}

#[expect(
    unsafe_code,
    reason = "SecCodeCopyStaticCode is called through the raw binding above"
)]
fn static_code_of(code: &SecCode) -> Result<SecStaticCode, i32> {
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the code reference is live and the out pointer is valid; the result is owned by
    // this function under the create rule.
    let status =
        unsafe { SecCodeCopyStaticCode(code.as_concrete_TypeRef().cast(), 0, &raw mut out) };
    if status != 0 || out.is_null() {
        return Err(status);
    }
    // SAFETY: the call succeeded and set a non-null reference this function now owns.
    Ok(unsafe { SecStaticCode::wrap_under_create_rule(out.cast()) })
}

/// The identifier and team of a static code object.
#[expect(
    unsafe_code,
    reason = "SecCodeCopySigningInformation and its keys are called through the raw binding above"
)]
pub fn signing_info(code: &SecStaticCode) -> SigningInfo {
    let mut info = SigningInfo::default();
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the static code reference is live and the out pointer valid; the dictionary comes
    // back under the create rule and is released when the wrapper drops.
    let status = unsafe {
        SecCodeCopySigningInformation(
            code.as_concrete_TypeRef().cast(),
            KSEC_CS_SIGNING_INFORMATION,
            &raw mut out,
        )
    };
    if status == 0 && !out.is_null() {
        // SAFETY: the call succeeded and the dictionary is owned here under the create rule.
        let dict: CFDictionary<CFString, CFType> =
            unsafe { CFDictionary::wrap_under_create_rule(out.cast()) };
        // SAFETY: the key is one of the framework's constant strings, which it sets before any
        // caller runs and never changes; it is only read.
        info.identifier = dictionary_string(&dict, unsafe { kSecCodeInfoIdentifier });
        // SAFETY: as for the identifier's key.
        info.team = dictionary_string(&dict, unsafe { kSecCodeInfoTeamIdentifier });
    }
    info
}

/// What a program's or bundle's signature on disk says about it: its identifier and team, and its
/// code directory hash, which names exactly these signed bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileCode {
    pub signing: SigningInfo,
    pub code_directory_hash: Option<Vec<u8>>,
}

/// The signature of the code at `path`, a program or a bundle, read without validating it: the
/// code directory hash says which signed bytes they are, and the team who signed them. An
/// unsigned file, or one the framework can't open, is the framework's status.
#[expect(
    unsafe_code,
    reason = "SecCodeCopySigningInformation and its keys are called through the raw binding above"
)]
pub fn file_code(path: &Path) -> Result<FileCode, i32> {
    let url = CFURL::from_path(path, path.is_dir()).ok_or(ERR_SEC_PARAM)?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).map_err(|e| e.code())?;
    let mut out: *mut c_void = std::ptr::null_mut();
    // SAFETY: the static code reference is live and the out pointer valid; the dictionary comes
    // back under the create rule and is released when the wrapper drops.
    let status = unsafe {
        SecCodeCopySigningInformation(
            code.as_concrete_TypeRef().cast(),
            KSEC_CS_SIGNING_INFORMATION,
            &raw mut out,
        )
    };
    if status != 0 || out.is_null() {
        return Err(status);
    }
    // SAFETY: the call succeeded and the dictionary is owned here under the create rule.
    let dict: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(out.cast()) };
    // SAFETY: the keys are the framework's constant strings, which live for the process and are
    // only read; wrapping one under the get rule neither frees nor leaks it.
    let unique_key = unsafe { CFString::wrap_under_get_rule(kSecCodeInfoUnique.cast()) };
    let code_directory_hash = dict
        .find(&unique_key)
        .and_then(|value| value.downcast::<CFData>())
        .map(|data| data.bytes().to_vec());
    Ok(FileCode {
        signing: SigningInfo {
            // SAFETY: as for the hash's key.
            identifier: dictionary_string(&dict, unsafe { kSecCodeInfoIdentifier }),
            // SAFETY: as for the hash's key.
            team: dictionary_string(&dict, unsafe { kSecCodeInfoTeamIdentifier }),
        },
        code_directory_hash,
    })
}

/// `errSecParam`: a path that makes no URL.
const ERR_SEC_PARAM: i32 = -50;

/// The signature of the code at `path`, a program or a bundle, once it holds for everything it
/// covers: every page of the program in every architecture and, for a bundle, its `Info.plist`,
/// its resources and that nothing else lies in it. Whoever signed it, and whether macOS would start
/// it, is not judged. Nothing is started. Code that is unsigned, changed since it was signed or a
/// bundle its program's signature doesn't seal is the framework's status.
pub fn verified_code(path: &Path) -> Result<FileCode, i32> {
    let any = "always".parse::<SecRequirement>().map_err(|e| e.code())?;
    let url = CFURL::from_path(path, path.is_dir()).ok_or(ERR_SEC_PARAM)?;
    let code = SecStaticCode::from_path(&url, Flags::NONE).map_err(|e| e.code())?;
    code.check_validity(
        Flags::STRICT_VALIDATE | Flags::CHECK_ALL_ARCHITECTURES | Flags::NO_NETWORK_ACCESS,
        &any,
    )
    .map_err(|e| e.code())?;
    file_code(path)
}

/// The calling process's own signing identifier and team, read on a thread of its own while the
/// caller waits. Reading them from a certificate signature evaluates the certificate chain
/// (`SecTrustEvaluateIfNecessary`), and in a process that links AppKit, as the runtime helper
/// does, Security logs a fault for every evaluation started on the main thread, which is where
/// the binaries build their configuration.
pub fn own_signing_info() -> Result<SigningInfo, i32> {
    on_own_thread(read_own_signing_info)
}

fn read_own_signing_info() -> Result<SigningInfo, i32> {
    let code = SecCode::for_self(Flags::NONE).map_err(|e| e.code())?;
    Ok(signing_info(&static_code_of(&code)?))
}

/// Runs `read` on a new thread and waits for it, so a Security call never starts on the
/// caller's thread, the main thread included. Where no thread can be started, `read` runs on
/// the caller's thread, which costs only the fault; a panic in it reaches the caller as if
/// `read` had run there.
fn on_own_thread<T: Send>(read: fn() -> T) -> T {
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("own-signature".to_owned())
            .spawn_scoped(scope, read)
        {
            Ok(reading) => reading
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => read(),
        }
    })
}

/// The designated requirement every Overcoil executable is signed with
/// (`spec/decisions/0047-sign-releases-with-developer-id-and-trust-the-team.md`), for one
/// identifier and team: Apple's anchor and the team, and either the Developer ID intermediate
/// with a Developer ID Application leaf, which a release is signed with, or the development
/// intermediate, which the owner's local builds are, so each reaches the other's runtime.
/// `scripts/bundle-checks.sh`'s `requirement_for`, which the signing scripts sign with, writes
/// the same text, and a test compares the two.
pub fn requirement_text(identifier: &str, team: &str) -> String {
    format!(
        "identifier \"{identifier}\" and anchor apple generic and certificate leaf[subject.OU] = \
         \"{team}\" and (certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and \
         certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ or \
         certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */)"
    )
}

/// Why the verifier could not be built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifierError {
    OwnSignatureUnreadable(i32),
    NoTeam,
    RequirementInvalid(i32),
}

impl fmt::Display for VerifierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OwnSignatureUnreadable(status) => {
                write!(f, "own code signature unreadable ({status})")
            }
            Self::NoTeam => f.write_str("own code signature carries no team identifier"),
            Self::RequirementInvalid(status) => write!(f, "requirement invalid ({status})"),
        }
    }
}

impl std::error::Error for VerifierError {}

/// Why a peer is refused, with the Security framework status where one was returned.
#[derive(Debug)]
pub enum Rejection {
    NoAuditToken(io::Error),
    PeerUserDiffers,
    GuestNotFound(i32),
    StaticCodeUnavailable(i32),
    DynamicCheckFailed(i32),
    StaticCheckFailed(i32),
}

impl fmt::Display for Rejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAuditToken(error) => write!(f, "no audit token: {error}"),
            Self::PeerUserDiffers => f.write_str("peer user differs"),
            Self::GuestNotFound(status) => write!(f, "no code object for the peer ({status})"),
            Self::StaticCodeUnavailable(status) => {
                write!(f, "no static code for the peer ({status})")
            }
            Self::DynamicCheckFailed(status) => write!(f, "dynamic check failed ({status})"),
            Self::StaticCheckFailed(status) => write!(f, "static check failed ({status})"),
        }
    }
}

impl std::error::Error for Rejection {}

/// The verifier: the requirement text for the app, built once from the runtime's own team.
/// The requirement is compiled per check, so the verifier holds no framework object and can
/// be shared between threads.
#[derive(Debug, Clone)]
pub struct AuditTokenVerifier {
    text: String,
    team: String,
}

impl AuditTokenVerifier {
    /// Reads the calling process's own signature for its team and builds the requirement the
    /// app must satisfy. A process without a team could never tell the app from anything else,
    /// so it gets [`VerifierError::NoTeam`] and must refuse to serve.
    pub fn from_own_signature(app_identifier: &str) -> Result<Self, VerifierError> {
        let own = own_signing_info().map_err(VerifierError::OwnSignatureUnreadable)?;
        let team = own.team.ok_or(VerifierError::NoTeam)?;
        Self::for_team(app_identifier, &team)
    }

    /// The verifier for an explicit team, which a test on a signed build may use to judge a
    /// file on disk.
    pub fn for_team(app_identifier: &str, team: &str) -> Result<Self, VerifierError> {
        let text = requirement_text(app_identifier, team);
        text.parse::<SecRequirement>()
            .map_err(|e| VerifierError::RequirementInvalid(e.code()))?;
        Ok(Self {
            text,
            team: team.to_owned(),
        })
    }

    pub fn team(&self) -> &str {
        &self.team
    }

    pub fn requirement_text(&self) -> &str {
        &self.text
    }

    fn requirement(&self) -> Result<SecRequirement, i32> {
        self.text.parse::<SecRequirement>().map_err(|e| e.code())
    }

    /// Identifies the peer from the kernel's record of the connection and verifies its code
    /// signature, dynamically and on disk. Returns the token the runtime compares later.
    #[expect(
        unsafe_code,
        reason = "geteuid is a C library call, and the standard library exposes no user ID"
    )]
    pub fn verify(&self, socket: BorrowedFd<'_>) -> Result<AuditToken, Rejection> {
        let token = peer_audit_token(socket).map_err(Rejection::NoAuditToken)?;
        // SAFETY: geteuid has no preconditions.
        if token.euid() != unsafe { libc::geteuid() } {
            return Err(Rejection::PeerUserDiffers);
        }
        let requirement = self.requirement().map_err(Rejection::GuestNotFound)?;
        let token_data = CFData::from_buffer(&token.bytes());
        let mut attributes = GuestAttributes::new();
        attributes.set_audit_token(token_data.as_concrete_TypeRef());
        let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
            .map_err(|e| Rejection::GuestNotFound(e.code()))?;
        let static_code = static_code_of(&code).map_err(Rejection::StaticCodeUnavailable)?;
        // The kernel's view of the running image: unsigned, ad-hoc, or failing the requirement.
        code.check_validity(Flags::NONE, &requirement)
            .map_err(|e| Rejection::DynamicCheckFailed(e.code()))?;
        // The whole code on disk, nested code and resources included, against the same
        // requirement.
        static_code
            .check_validity(
                Flags::CHECK_NESTED_CODE | Flags::STRICT_VALIDATE,
                &requirement,
            )
            .map_err(|e| Rejection::StaticCheckFailed(e.code()))?;
        Ok(token)
    }

    /// The static check applied to a file on disk without executing it, with the same
    /// requirement and flags the peer check uses.
    pub fn verify_file(&self, path: &Path) -> Result<SigningInfo, Rejection> {
        let requirement = self.requirement().map_err(Rejection::GuestNotFound)?;
        let url = CFURL::from_path(path, path.is_dir())
            .ok_or_else(|| Rejection::NoAuditToken(io::Error::other("path is not a URL")))?;
        let code = SecStaticCode::from_path(&url, Flags::NONE)
            .map_err(|e| Rejection::StaticCodeUnavailable(e.code()))?;
        let signer = signing_info(&code);
        code.check_validity(
            Flags::CHECK_NESTED_CODE | Flags::STRICT_VALIDATE,
            &requirement,
        )
        .map_err(|e| Rejection::StaticCheckFailed(e.code()))?;
        Ok(signer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_requirement_names_the_identifier_the_team_and_either_apple_intermediate() {
        let text = requirement_text("dev.overcoil.app", "ABCDE12345");
        assert!(text.starts_with("identifier \"dev.overcoil.app\" and anchor apple generic"));
        assert!(text.contains("certificate leaf[subject.OU] = \"ABCDE12345\" and ("));
        assert!(text.contains(
            "(certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ or "
        ));
        assert!(text.ends_with(" or certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */)"));
        assert!(!text.contains("cdhash"));
        let verifier = AuditTokenVerifier::for_team("dev.overcoil.app", "ABCDE12345").unwrap();
        assert_eq!(verifier.team(), "ABCDE12345");
        assert_eq!(verifier.requirement_text(), text);
    }

    /// The signing scripts sign with the text `scripts/bundle-checks.sh`'s `requirement_for`
    /// writes, and the peer check asks for this one: they are the same, for every identifier
    /// Overcoil signs.
    #[test]
    fn the_signing_scripts_sign_with_the_requirement_the_peer_check_asks_for() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/bundle-checks.sh");
        for identifier in [
            "dev.overcoil.app",
            "dev.overcoil.runtime",
            "dev.overcoil.cli",
            "dev.overcoil.bash",
        ] {
            for team in ["ABCDE12345", "8XXACAU7T2"] {
                let output = std::process::Command::new("/bin/bash")
                    .args(["-c", ". \"$1\"; requirement_for \"$2\" \"$3\"", "bash"])
                    .arg(&script)
                    .args([identifier, team])
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
                assert_eq!(
                    String::from_utf8(output.stdout).unwrap(),
                    requirement_text(identifier, team),
                    "{identifier} {team}"
                );
            }
        }
    }

    #[test]
    fn the_own_signature_is_read_on_a_thread_other_than_the_callers() {
        let caller = std::thread::current().id();
        let reader = on_own_thread(|| {
            (
                std::thread::current().id(),
                std::thread::current().name().map(str::to_owned),
            )
        });
        assert_ne!(reader.0, caller);
        assert_eq!(reader.1.as_deref(), Some("own-signature"));
        assert_eq!(own_signing_info(), read_own_signing_info());
    }

    #[test]
    fn a_panic_on_the_reading_thread_reaches_the_caller() {
        let caught = std::panic::catch_unwind(|| on_own_thread(|| -> u8 { panic!("read failed") }));
        let payload = caught.unwrap_err();
        assert_eq!(payload.downcast_ref::<&str>(), Some(&"read failed"));
    }

    #[test]
    fn the_token_bytes_are_the_eight_words_in_native_order() {
        let token = AuditToken {
            val: [0, 501, 0, 0, 0, 42, 0, 7],
        };
        assert_eq!(token.euid(), 501);
        assert_eq!(token.pid(), 42);
        assert_eq!(token.pidversion(), 7);
        let bytes = token.bytes();
        assert_eq!(&bytes[4..8], &501u32.to_ne_bytes());
        assert_eq!(&bytes[28..32], &7u32.to_ne_bytes());
    }

    #[test]
    fn a_files_code_directory_hash_names_its_bytes() {
        let own = std::env::current_exe().unwrap();
        let first = file_code(&own).unwrap();
        assert_eq!(first.signing.team, None);
        let hash = first.code_directory_hash.clone().unwrap();
        assert!(hash.len() >= 20);
        assert_eq!(file_code(&own).unwrap(), first);
        let system = file_code(Path::new("/bin/sh")).unwrap();
        assert_ne!(system.code_directory_hash, Some(hash));
        let dir =
            std::env::temp_dir().join(format!("overcoil-peer-file-code-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let unsigned = dir.join("unsigned");
        std::fs::write(&unsigned, b"not code").unwrap();
        // An unsigned file has no code directory: the framework refuses it or reports no hash.
        if let Ok(code) = file_code(&unsigned) {
            assert_eq!(code.code_directory_hash, None);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_code_its_signature_still_covers_is_verified() {
        let own = std::env::current_exe().unwrap();
        assert_eq!(verified_code(&own), file_code(&own));
        let dir =
            std::env::temp_dir().join(format!("overcoil-peer-verified-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A changed page leaves the code directory, and so its hash, as it was.
        let changed = dir.join("changed");
        let mut bytes = std::fs::read("/bin/bash").unwrap();
        std::fs::write(&changed, &bytes).unwrap();
        let signed = verified_code(&changed).unwrap();
        for at in (0..bytes.len() / 2).step_by(64 * 1024).skip(1) {
            bytes[at] ^= 0xff;
        }
        std::fs::write(&changed, &bytes).unwrap();
        assert_eq!(file_code(&changed).unwrap(), signed);
        assert!(verified_code(&changed).is_err());
        let unsigned = dir.join("unsigned");
        std::fs::write(&unsigned, b"not code").unwrap();
        assert!(verified_code(&unsigned).is_err());
        assert!(verified_code(&dir.join("missing")).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_test_binary_is_ad_hoc_signed_and_has_no_team() {
        // cargo's output on Apple silicon is ad-hoc signed by the linker, which carries no team.
        let own = own_signing_info().unwrap();
        assert_eq!(own.team, None);
        assert_eq!(
            AuditTokenVerifier::from_own_signature("dev.overcoil.app").unwrap_err(),
            VerifierError::NoTeam
        );
    }
}
