//! The store's platform calls, kept here so the rest of the crate stays safe code.

/// The user ID the runtime runs as, which the store's path check compares file ownership against.
#[expect(
    unsafe_code,
    reason = "getuid is a C library call, and the standard library exposes no user ID"
)]
pub(crate) fn current_uid() -> u32 {
    // SAFETY: getuid takes no arguments, cannot fail and reads no memory the caller owns.
    unsafe { libc::getuid() }
}

/// A new chain key: 32 bytes from the kernel's random source.
pub(crate) fn random_key() -> std::io::Result<[u8; crate::keys::KEY_BYTES]> {
    use std::io::Read;
    let mut key = [0u8; crate::keys::KEY_BYTES];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut key)?;
    Ok(key)
}
