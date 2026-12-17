//! The hexadecimal SHA-256 the runtime's proofs and deduplication keys use. The full-file
//! revision, the executable digest and the parameter-schema digest come from the `format` crate,
//! which computes them as `spec/format/digests.md` says.

pub use overcoil_store::crypto::sha256_hex;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digests_are_sha256_of_the_bytes() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
