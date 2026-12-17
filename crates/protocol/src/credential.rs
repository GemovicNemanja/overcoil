//! The client credential file: `spec/protocol/credential.schema.json`.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{EnrollmentId, Key, PrincipalId, Time};

/// The one credential file version this crate reads, carried in `overcoil_credential`.
pub const CREDENTIAL_VERSION: u32 = 1;

/// The content of `<support>/clients/<name>.json`. The key is a secret, so [`fmt::Debug`] never
/// shows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub overcoil_credential: u32,
    pub principal_id: PrincipalId,
    pub name: String,
    pub key: Key,
    pub enrollment_id: EnrollmentId,
    pub created_at: Time,
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credential")
            .field("overcoil_credential", &self.overcoil_credential)
            .field("principal_id", &self.principal_id)
            .field("name", &self.name)
            .field("key", &"[redacted]")
            .field("enrollment_id", &self.enrollment_id)
            .field("created_at", &self.created_at)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_shows_the_key() {
        let credential = Credential {
            overcoil_credential: CREDENTIAL_VERSION,
            principal_id: "prn_0000000000000000000000000".to_owned(),
            name: "cli".to_owned(),
            key: "fake-key-that-must-not-appear".to_owned(),
            enrollment_id: "enr_0000000000000000000000000".to_owned(),
            created_at: "2026-01-01T00:00:00Z".to_owned(),
        };
        let shown = format!("{credential:?}");
        assert!(!shown.contains("fake-key"));
        assert!(shown.contains("[redacted]"));
    }
}
