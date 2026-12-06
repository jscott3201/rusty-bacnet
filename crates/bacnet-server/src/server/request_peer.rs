use bacnet_encoding::npdu::NpduAddress;
use bacnet_transport::port::{ScPrincipal, TransportProvenance};
use bacnet_types::MacAddr;

/// Logical inbound source. [`canonical_requester`] builds the two claimed
/// forms, shared by exact duplicate detection and the replay caches;
/// [`admission_requester`] builds the key of the per-peer shares and of the
/// password throttle (#2954), which adds the one authenticated form,
/// `DirectSc` (#2936).
///
/// Not `Clone` (#2945): a copy is [`copy_for_admission`] on request
/// admission's path and [`copied`] everywhere else, so each caller names
/// the one it takes.
///
/// [`copy_for_admission`]: Self::copy_for_admission
/// [`copied`]: Self::copied
#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) enum CanonicalRequester {
    /// The immediate source MAC: a claim, not an authenticated principal
    /// (a hub-relayed BACnet/SC VMAC included).
    Direct(MacAddr),
    /// A valid routed source's network and address: a claim too, whichever
    /// link and peer forwarded it.
    Routed(NpduAddress),
    /// A direct BACnet/SC peer making its own request (#2936): the leaf
    /// certificate its TLS handshake verified. Only
    /// [`admission_requester`] builds it. It holds neither the VMAC, which
    /// the peer chooses, nor the connection's incarnation, so the key
    /// follows the certificate across VMACs and reconnections. A third
    /// variant rather than a field on `Direct`, so the other two keep
    /// their bytes, their hash and their copy.
    DirectSc(CertificateKey),
}

/// A verified leaf certificate's SHA-256, as [`CanonicalRequester`] holds
/// it: in a [`MacAddr`], like the other two variants' addresses, although
/// it is no address.
///
/// The shape is for the requests that never build one. With the 32 bytes
/// held inline (an `ScPrincipal`), one variant owned no heap and the
/// other two might, so every drop, comparison and move of a requester
/// first had to tell them apart: 10 to 12 more instructions for every
/// confirmed request on every link (perf-counts run 47559673263, mostly
/// the admission guard's drop, the duplicate tracker's entry and
/// `try_spawn`). Three variants that each own one `MacAddr` are handled
/// alike. The cost moves to the direct BACnet/SC requests alone: 32
/// bytes are past a `MacAddr`'s inline room, so each key and each copy
/// of one is an allocation.
#[derive(PartialEq, Eq, Hash)]
pub(super) struct CertificateKey(MacAddr);

impl CertificateKey {
    fn of(principal: ScPrincipal) -> Self {
        Self(MacAddr::from_slice(&principal.leaf_sha256()))
    }
}

impl std::fmt::Debug for CertificateKey {
    /// The first eight hex digits, as `ScPrincipal` shows.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "CertificateKey(sha256:")?;
        self.0
            .iter()
            .take(4)
            .try_for_each(|octet| write!(f, "{octet:02x}"))?;
        write!(f, "..)")
    }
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
            Self::DirectSc(key) => Self::DirectSc(CertificateKey(MacAddr::from_slice(&key.0))),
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
            Self::DirectSc(key) => Self::DirectSc(CertificateKey(MacAddr::from_slice(&key.0))),
        }
    }
}

fn copy_address(source: &NpduAddress) -> NpduAddress {
    NpduAddress {
        network: source.network,
        mac_address: MacAddr::from_slice(&source.mac_address),
    }
}

/// The claimed source of a request: a valid routed source's network and
/// address, otherwise the immediate source MAC. Never `DirectSc`.
pub(super) fn canonical_requester(
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
) -> CanonicalRequester {
    source_network
        .filter(|source| (1..=0xfffe).contains(&source.network) && !source.mac_address.is_empty())
        .map(|source| CanonicalRequester::Routed(copy_address(source)))
        .unwrap_or_else(|| CanonicalRequester::Direct(MacAddr::from_slice(source_mac)))
}

/// The key of a request's per-peer shares: request admission's and the
/// segmented senders' (#2936), and the password throttle's per-source
/// bucket (#2954). It is [`canonical_requester`]'s, except for
/// a direct BACnet/SC peer making its own request, which is keyed by its
/// verified certificate:
///
/// - two connections with different certificates and one VMAC have
///   separate shares, so neither holder's in-flight work counts against
///   the other when one takes over the VMAC;
/// - one certificate under several VMACs has one share, at once or in turn,
///   so a new VMAC is no fresh share.
///
/// Every other source keeps its claimed key: B/IP, B/IPv6, MS/TP and
/// Ethernet peers, a BACnet/SC peer behind a hub (its relayed VMAC), and
/// any valid routed source, also one a direct BACnet/SC peer forwards.
///
/// A link that carries no verified peer pays one test of the provenance
/// here; the direct BACnet/SC case is kept out of line so that it adds
/// nothing else to those requests' path (#2817, #2913). Always inlined:
/// under `#[inline]` alone the test stayed a call of its own on every
/// request (perf-counts run 47559673263).
#[inline(always)]
pub(super) fn admission_requester(
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    provenance: &TransportProvenance,
) -> CanonicalRequester {
    if provenance.is_direct_peer() {
        return direct_sc_requester(source_mac, source_network, provenance);
    }
    canonical_requester(source_mac, source_network)
}

/// [`admission_requester`] for a request from a verified direct BACnet/SC
/// connection: the routed source it forwards, otherwise its certificate.
/// Not inlined, so the callers on every request's path hold only its call
/// (#2817); not `#[cold]`, which can move a caller's layout (#2820).
#[inline(never)]
fn direct_sc_requester(
    source_mac: &[u8],
    source_network: Option<&NpduAddress>,
    provenance: &TransportProvenance,
) -> CanonicalRequester {
    match (
        canonical_requester(source_mac, source_network),
        provenance.principal(),
    ) {
        (CanonicalRequester::Direct(_), Some(principal)) => {
            CanonicalRequester::DirectSc(CertificateKey::of(principal))
        }
        (claimed, _) => claimed,
    }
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

    /// The certificate variant costs the type no bytes (#2936): it is as
    /// large as it was with the two claimed variants alone, so the guards
    /// and maps that hold one keep their size. Both copies keep a
    /// certificate key whole and own their bytes, and it equals no claimed
    /// key, not even a link MAC of the same 32 bytes. Its `Debug` shows a
    /// prefix of the digest only.
    #[test]
    fn a_certificate_key_keeps_the_type_its_size_and_copies_whole() {
        #[allow(dead_code, reason = "measured, never built")]
        enum Claimed {
            Direct(MacAddr),
            Routed(NpduAddress),
        }
        assert_eq!(
            std::mem::size_of::<CanonicalRequester>(),
            std::mem::size_of::<Claimed>()
        );
        let key = |octet| {
            CanonicalRequester::DirectSc(CertificateKey::of(ScPrincipal::from_leaf_sha256(
                [octet; 32],
            )))
        };
        for copy in [
            CanonicalRequester::copy_for_admission,
            CanonicalRequester::copied,
        ] {
            assert_eq!(copy(&key(7)), key(7));
            assert_ne!(copy(&key(7)), key(8));
        }
        assert_ne!(key(7), canonical_requester(&[7; 32], None));
        assert_eq!(
            format!("{:?}", key(0xab)),
            "DirectSc(CertificateKey(sha256:abababab..))"
        );
    }

    /// A request with no verified direct peer behind it keeps its claimed
    /// key in the per-peer shares: its link MAC, or its valid routed source
    /// (#2936). The direct BACnet/SC cases run over real TLS in
    /// `direct_principal_admission_tests`, and a hub's relayed origin in
    /// `rb07_provenance_tests`.
    #[test]
    fn an_unverified_request_keeps_its_claimed_admission_key() {
        let unverified = TransportProvenance::unverified();
        let routed = |network| NpduAddress {
            network,
            mac_address: MacAddr::from_slice(&[1, 2, 3]),
        };
        for mac in [&[9][..], &[10, 0, 0, 1, 0xBA, 0xC0], &[0x22; 6]] {
            for source in [None, Some(routed(7)), Some(routed(0)), Some(routed(0xffff))] {
                let key = admission_requester(mac, source.as_ref(), &unverified);
                assert_eq!(key, canonical_requester(mac, source.as_ref()));
                assert!(!matches!(key, CanonicalRequester::DirectSc(_)));
            }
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
