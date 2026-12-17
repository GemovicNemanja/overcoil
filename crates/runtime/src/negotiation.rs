//! Version negotiation: `spec/protocol/transport.md`.

/// The member an invalid offer is reported against.
pub const VERSIONS_FIELD: &str = "/params/versions";

/// The protocol versions this runtime speaks.
pub const RUNTIME_VERSIONS: [u64; 1] = [overcoil_protocol::PROTOCOL_VERSION as u64];

/// The outcome of an offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Negotiation {
    Selected(u64),
    /// No common version; `update_runtime` when the runtime's highest version is below the
    /// client's lowest, `update_client` otherwise.
    Incompatible {
        next_step: &'static str,
    },
    /// The offer isn't ascending, has a repeated version, is empty or holds a zero.
    InvalidOffer,
}

/// Selects the highest version both sides speak.
pub fn negotiate(offered: &[u64], runtime: &[u64]) -> Negotiation {
    if offered.is_empty()
        || offered.contains(&0)
        || offered.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Negotiation::InvalidOffer;
    }
    match offered
        .iter()
        .rev()
        .find(|version| runtime.contains(version))
    {
        Some(version) => Negotiation::Selected(*version),
        None => {
            let runtime_highest = runtime.iter().max().copied().unwrap_or(0);
            let client_lowest = offered.iter().min().copied().unwrap_or(0);
            Negotiation::Incompatible {
                next_step: if runtime_highest < client_lowest {
                    "update_runtime"
                } else {
                    "update_client"
                },
            }
        }
    }
}
