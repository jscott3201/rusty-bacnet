use bacnet_encoding::npdu::NpduAddress;
use bacnet_types::MacAddr;

/// Logical inbound source, not an authenticated principal (including on SC).
/// Shared only by exact duplicate detection and top-level request admission.
///
/// Not `Clone` (#2945): a copy is [`copy_for_admission`] on request
/// admission's path and [`copied`] everywhere else, so each caller names
/// the one it takes.
///
/// [`copy_for_admission`]: Self::copy_for_admission
/// [`copied`]: Self::copied
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) enum CanonicalRequester {
    Direct(MacAddr),
    Routed(NpduAddress),
}

impl CanonicalRequester {
    /// Request admission's copy, the key of its per-peer count, made for
    /// every confirmed request. It must keep admission as its one caller
    /// (tests aside): inlined there it costs the request path no call, and
    /// twice a second caller stopped the copy inlining and cost every
    /// confirmed request about 9 to 11 instructions (#2913, #2915;
    /// perf-counts runs 47473777870 and 47482288780). Any other copy is
    /// [`copied`](Self::copied) (#2945). Spelled out by hand: a derived
    /// clone copies each address a byte at a time (#1978).
    #[inline]
    pub(super) fn copy_for_admission(&self) -> Self {
        match self {
            Self::Direct(mac) => Self::Direct(MacAddr::from_slice(mac)),
            Self::Routed(source) => Self::Routed(copy_address(source)),
        }
    }

    /// The copy for every caller but request admission: the segmented
    /// senders' per-peer count (#2913), the password throttle's eviction
    /// (#2915) and any new caller. Take this one, not
    /// [`copy_for_admission`](Self::copy_for_admission), which must keep
    /// admission as its one caller to stay inlined on every confirmed
    /// request's path; a new copy on that path is measured with perf-counts
    /// before it lands. Not inlined itself: it runs once per segmented
    /// transfer or evicted source. Not `#[cold]` either (#2820). It spells
    /// the copy out rather than calling `copy_address`, which the request
    /// path calls too.
    #[inline(never)]
    pub(super) fn copied(&self) -> Self {
        match self {
            Self::Direct(mac) => Self::Direct(MacAddr::from_slice(mac)),
            Self::Routed(source) => Self::Routed(NpduAddress {
                network: source.network,
                mac_address: MacAddr::from_slice(&source.mac_address),
            }),
        }
    }
}

fn copy_address(source: &NpduAddress) -> NpduAddress {
    NpduAddress {
        network: source.network,
        mac_address: MacAddr::from_slice(&source.mac_address),
    }
}

pub(super) fn canonical_requester(
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
) -> CanonicalRequester {
    source_network
        .filter(|source| (1..=0xfffe).contains(&source.network) && !source.mac_address.is_empty())
        .map(|source| CanonicalRequester::Routed(copy_address(source)))
        .unwrap_or_else(|| CanonicalRequester::Direct(MacAddr::from_slice(source_mac)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `CanonicalRequester` is not `Clone`, so no caller can take a copy
    /// without naming which (#2945). A probe, as the `impls` crate makes
    /// one: the inherent constant applies only when the type is `Clone`,
    /// and the trait's default answers otherwise.
    const _: () = {
        #[allow(dead_code, reason = "a probe of types, never built")]
        struct Probe<T>(std::marker::PhantomData<T>);
        trait NotClone {
            const CLONE: bool = false;
        }
        impl<T> NotClone for Probe<T> {}
        impl<T: Clone> Probe<T> {
            const CLONE: bool = true;
        }
        assert!(!Probe::<CanonicalRequester>::CLONE);
        // The probe itself: a type that is `Clone` reads as one.
        assert!(Probe::<MacAddr>::CLONE);
    };

    /// A copied requester, by `copy_for_admission` or by `copied`, keeps
    /// the variant, the network and every address length, inline or
    /// spilled, and owns its bytes (#1978: the copy is by hand; #2913:
    /// `copied` is its twin).
    #[test]
    fn copied_requesters_preserve_address_network_variant_and_ownership() {
        let copies: [fn(&CanonicalRequester) -> CanonicalRequester; 2] = [
            CanonicalRequester::copy_for_admission,
            CanonicalRequester::copied,
        ];
        for copy in copies {
            let mut identities = std::collections::HashMap::new();
            for len in [0, 1, 3, 6, 7, 18, 23, 64] {
                let bytes: Vec<u8> = (0..len).map(|index| index as u8).collect();
                let routed = |network| {
                    CanonicalRequester::Routed(NpduAddress {
                        network,
                        mac_address: MacAddr::from_slice(&bytes),
                    })
                };
                for mut original in [
                    CanonicalRequester::Direct(MacAddr::from_slice(&bytes)),
                    routed(42),
                    routed(43),
                ] {
                    let copied = copy(&original);
                    assert_eq!(copied, original);
                    assert!(identities.insert(copy(&copied), len).is_none());
                    let (original_mac, copied_mac) = match (&mut original, &copied) {
                        (CanonicalRequester::Direct(a), CanonicalRequester::Direct(b)) => (a, b),
                        (CanonicalRequester::Routed(a), CanonicalRequester::Routed(b)) => {
                            (&mut a.mac_address, &b.mac_address)
                        }
                        _ => unreachable!(),
                    };
                    assert_eq!(copied_mac.as_slice(), bytes);
                    assert_eq!(copied_mac.spilled(), len > 6);
                    original_mac.push(0xff);
                    assert_ne!(original, copied);
                    assert_eq!(identities.get(&copied), Some(&len));
                    assert!(!identities.contains_key(&original));
                }
            }
            assert_eq!(identities.len(), 24);
        }
    }

    /// A valid routed source is copied whole; any other falls back to the
    /// link MAC.
    #[test]
    fn routed_requesters_copy_the_source_address() {
        let source = NpduAddress {
            network: 7,
            mac_address: MacAddr::from_slice(&[1, 2, 3, 4, 5, 6, 7]),
        };
        assert_eq!(
            canonical_requester(&[9], Some(&source)),
            CanonicalRequester::Routed(source.clone())
        );
        for network in [0, 0xffff] {
            let source = NpduAddress {
                network,
                ..source.clone()
            };
            assert_eq!(
                canonical_requester(&[9], Some(&source)),
                CanonicalRequester::Direct(MacAddr::from_slice(&[9]))
            );
        }
    }
}
