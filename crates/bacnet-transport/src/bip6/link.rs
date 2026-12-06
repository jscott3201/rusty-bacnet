//! One normal-mode local IPv6 address and its OS interface owner.

use std::io;
use std::net::Ipv6Addr;

with_getifaddrs! {
    mod getifaddrs;
}
#[cfg(windows)]
mod windows;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct SelectedLink {
    pub address: Ipv6Addr,
    pub index: u32,
}

/// The prefixes that are on the selected link: those of every address the
/// OS reports for its interface. A source inside one, or a link-local one,
/// reached this node without crossing a router (#2971).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct OnLink(Vec<(Ipv6Addr, u8)>);

impl OnLink {
    /// The on-link prefixes `prefixes`, each an address and how many of its
    /// leading bits count.
    #[cfg(test)]
    pub(in crate::bip6) fn new(prefixes: impl IntoIterator<Item = (Ipv6Addr, u8)>) -> Self {
        Self(prefixes.into_iter().collect())
    }

    /// Whether `source` is on the link: link-local, or inside one of the
    /// interface's prefixes.
    pub(super) fn contains(&self, source: Ipv6Addr) -> bool {
        let inside = |(address, length): &(Ipv6Addr, u8)| {
            let mask = u128::MAX
                .checked_shl(128 - u32::from(*length).min(128))
                .unwrap_or(0);
            (source.to_bits() ^ address.to_bits()) & mask == 0
        };
        source.is_unicast_link_local() || self.0.iter().any(inside)
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    link: SelectedLink,
    /// The length of the address's on-link prefix, when the OS reports
    /// one. Without one only the address itself counts as on the link.
    prefix_length: Option<u8>,
    up: bool,
    multicast: bool,
    loopback: bool,
}

impl SelectedLink {
    /// The link `requested` selects, and the prefixes on it.
    pub async fn resolve(requested: Ipv6Addr) -> io::Result<(Self, OnLink)> {
        let candidates = tokio::task::spawn_blocking(enumerate)
            .await
            .map_err(io::Error::other)??;
        let link = select(requested, &candidates)?;
        Ok((link, on_link(link, &candidates)))
    }
}

/// The prefixes of every address on `link`'s interface that is up.
fn on_link(link: SelectedLink, candidates: &[Candidate]) -> OnLink {
    OnLink(
        candidates
            .iter()
            .filter(|candidate| candidate.up && candidate.link.index == link.index)
            .filter_map(|candidate| {
                let length = match candidate.prefix_length.unwrap_or(128) {
                    // No mask the OS means: taken as it reads, every source
                    // would be on the link.
                    0 => return None,
                    // An address given by DHCPv6 often comes as a /128, its
                    // on-link prefix known only to the routing table. Its
                    // neighbours share its /64 in practice, and a duplicate
                    // VMAC among them must not be invisible to the probe.
                    128 if !candidate.loopback => 64,
                    length => length,
                };
                Some((candidate.link.address, length))
            })
            .collect(),
    )
}

fn selection_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::AddrNotAvailable, message)
}

fn select(requested: Ipv6Addr, candidates: &[Candidate]) -> io::Result<SelectedLink> {
    let mut viable: Vec<_> = candidates
        .iter()
        .filter(|candidate| {
            candidate.up
                && (candidate.multicast || candidate.loopback)
                && candidate.link.index != 0
                && !candidate.link.address.is_unspecified()
                && !candidate.link.address.is_multicast()
                && candidate.link.address.to_ipv4_mapped().is_none()
        })
        .copied()
        .collect();
    viable.sort_unstable_by_key(|candidate| (candidate.link.index, candidate.link.address));
    viable.dedup_by_key(|candidate| (candidate.link.index, candidate.link.address));
    if !requested.is_unspecified() {
        viable.retain(|candidate| candidate.link.address == requested);
    } else {
        if viable.iter().any(|candidate| !candidate.loopback) {
            viable.retain(|candidate| !candidate.loopback);
        }
        if let Some(first) = viable.first()
            && viable
                .iter()
                .any(|candidate| candidate.link.index != first.link.index)
        {
            return Err(selection_error(
                "multiple usable IPv6 interfaces; configure a concrete local IPv6 address",
            ));
        }
        if viable
            .iter()
            .any(|candidate| !candidate.link.address.is_unicast_link_local())
        {
            viable.retain(|candidate| !candidate.link.address.is_unicast_link_local());
        }
    }
    match viable.as_slice() {
        [candidate] => Ok(candidate.link),
        [] => Err(selection_error(
            "no usable local IPv6 address/interface matches selection",
        )),
        _ => Err(selection_error(
            "ambiguous local IPv6 address selection; configure one uniquely owned concrete address",
        )),
    }
}

with_getifaddrs! {
    fn enumerate() -> io::Result<Vec<Candidate>> {
        getifaddrs::enumerate()
    }
}

#[cfg(windows)]
fn enumerate() -> io::Result<Vec<Candidate>> {
    windows::enumerate()
}

without_interface_list! {
    fn enumerate() -> io::Result<Vec<Candidate>> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "selected IPv6 interfaces are unsupported",
        ))
    }
}

#[cfg(test)]
mod tests;
