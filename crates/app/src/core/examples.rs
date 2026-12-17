//! The verification line `example.list` reports for a command's current version and examples
//! revision, which a version's page reads for its Examples row (`spec/design/core-screens.md`,
//! the decision window; `spec/testing/`). The runtime has judged the line; it is read here
//! leniently, for display only.

use overcoil_protocol::ops::{ExampleListResult, ExampleVerification};

/// The line `example.list` reports for the command's current version and examples revision:
/// the pair the approval records. None without saved examples.
pub(crate) fn current_line(
    listing: &ExampleListResult,
    executable_digest: Option<&str>,
) -> Option<ExampleVerification> {
    let revision = listing.examples_revision.as_deref()?;
    listing
        .verification
        .iter()
        .find(|line| {
            line.examples_revision == revision
                && executable_digest.is_none_or(|digest| line.executable_digest == digest)
        })
        .cloned()
}
