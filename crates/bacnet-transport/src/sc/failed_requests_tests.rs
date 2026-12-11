//! The ring alone: which entry a failure replaces, what a flood leaves, and
//! what an entry may hold.
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use bacnet_types::constructed::{BACnetHostAddress, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::sc_port::MAX_ERROR_DETAILS;

use super::*;

fn from(ip: impl Into<IpAddr>, port: u16) -> FailedRequest {
    FailedRequest {
        peer: SocketAddr::new(ip.into(), port),
        claimed: None,
        failure: RequestFailure::TLS_TIMEOUT,
    }
}

fn v4(host: u32) -> Ipv4Addr {
    Ipv4Addr::from_bits(0x0a00_0000 + host)
}

/// The peers held, in the ring's order.
fn peers(ring: &FailedRequests) -> Vec<String> {
    (ring.shown().iter())
        .map(|request| match &request.peer_address.host {
            BACnetHostAddress::Ip(ip) => format!("{ip}:{}", request.peer_address.port),
            other => panic!("an IP address, not {other:?}"),
        })
        .collect()
}

/// A later failure from a source already held takes that entry's place and
/// becomes the latest; nothing else moves.
#[test]
fn a_source_keeps_only_its_latest_failure() {
    let mut ring = FailedRequests::new();
    ring.put(Stamp::Never, from(v4(1), 1000));
    ring.put(Stamp::Never, from(v4(2), 2000));
    ring.put(
        Stamp::Never,
        FailedRequest {
            claimed: Some(([9; 6], [8; 16])),
            failure: RequestFailure::refused((
                ErrorClass::COMMUNICATION,
                ErrorCode::NODE_DUPLICATE_VMAC,
            )),
            ..from(v4(1), 1001)
        },
    );
    assert_eq!(peers(&ring), ["10.0.0.2:2000", "10.0.0.1:1001"]);
    let latest = &ring.shown()[1];
    assert_eq!(latest.peer_vmac, Some([9; 6]));
    assert_eq!(latest.peer_uuid, Some([8; 16]));
    assert_eq!(
        latest.error,
        (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC)
    );
    assert_eq!(
        latest.error_details.as_deref(),
        Some("Connect-Request refused")
    );
    assert_eq!(latest.timestamp, UNSPECIFIED_DATE_TIME);
    // The first entry claimed nothing.
    assert_eq!(ring.shown()[0].peer_vmac, None);
    assert_eq!(ring.shown()[0].peer_uuid, None);
}

/// A source is an IPv4 address whatever the port, an IPv4-mapped IPv6
/// address counted as its IPv4 address, or the /64 of an IPv6 address.
#[test]
fn a_source_is_an_ipv4_address_or_an_ipv6_net() {
    let mut ring = FailedRequests::new();
    let net = |subnet: u16, host: u16| Ipv6Addr::new(0x2001, 0xdb8, 0, subnet, 0, 0, 0, host);
    ring.put(Stamp::Never, from(v4(1), 1));
    ring.put(Stamp::Never, from(v4(1).to_ipv6_mapped(), 2));
    assert_eq!(ring.shown().len(), 1, "a mapped address is its IPv4 one");
    ring.put(Stamp::Never, from(net(1, 1), 3));
    ring.put(Stamp::Never, from(net(1, 0xffff), 4));
    assert_eq!(ring.shown().len(), 2, "one /64, one entry");
    ring.put(Stamp::Never, from(net(2, 1), 5));
    assert_eq!(ring.shown().len(), 3, "another /64, another entry");
    assert_eq!(ring.shown()[1].peer_address.port, 4);
}

/// A full ring gives up its oldest entry for a new source, and a source
/// that failed again since is no longer the oldest.
#[test]
fn a_full_ring_gives_up_its_oldest_entry() {
    let mut ring = FailedRequests::new();
    for host in 0..FAILED_REQUESTS_KEPT as u32 {
        ring.put(Stamp::Never, from(v4(host), 1));
    }
    assert_eq!(ring.shown().len(), FAILED_REQUESTS_KEPT);
    // Source 0 fails again, so source 1 is now the oldest.
    ring.put(Stamp::Never, from(v4(0), 2));
    ring.put(Stamp::Never, from(v4(100), 1));
    let held = peers(&ring);
    assert_eq!(held.len(), FAILED_REQUESTS_KEPT);
    assert!(!held.contains(&"10.0.0.1:1".to_owned()), "{held:?}");
    assert_eq!(held[0], "10.0.0.2:1");
    assert_eq!(held[held.len() - 2..], ["10.0.0.0:2", "10.0.0.100:1"]);
}

/// A flood from many sources, and one from a single source, leave the ring
/// at its fixed size with the latest of them.
#[test]
fn a_flood_never_grows_the_ring() {
    let mut ring = FailedRequests::new();
    for host in 0..100_000u32 {
        ring.put(Stamp::Never, from(v4(host), 1));
        assert!(ring.shown().len() <= FAILED_REQUESTS_KEPT);
    }
    let held = peers(&ring);
    assert_eq!(held.len(), FAILED_REQUESTS_KEPT);
    assert_eq!(held[0], format!("{}:1", v4(100_000 - 16)));
    assert_eq!(held[15], format!("{}:1", v4(99_999)));

    // One source, every port: one entry, and the others stay.
    for port in 0..=u16::MAX {
        ring.put(Stamp::Never, from(v4(7), port));
    }
    let held = peers(&ring);
    assert_eq!(held.len(), FAILED_REQUESTS_KEPT);
    assert_eq!(held[15], "10.0.0.7:65535");
    assert_eq!(held[14], format!("{}:1", v4(99_999)));
}

/// Every reason an entry can carry has words a row can show: printable
/// ASCII within the detail bound, fixed here, never a peer's.
#[test]
fn every_failure_has_bounded_words_of_ours() {
    let nak = (ErrorClass::COMMUNICATION, ErrorCode::HEADER_ENCODING_ERROR);
    let all = [
        RequestFailure::AT_CAPACITY,
        RequestFailure::TLS_TIMEOUT,
        RequestFailure::TLS_KEY_EXCHANGE,
        RequestFailure::TLS_AUTHENTICATION,
        RequestFailure::TLS_PEER_CHAIN,
        RequestFailure::TLS_NO_CERTIFICATE,
        RequestFailure::UPGRADE_FAILED,
        RequestFailure::UPGRADE_TIMEOUT,
        RequestFailure::CONNECT_TIMEOUT,
        RequestFailure::NOT_A_CONNECT_REQUEST,
        RequestFailure::RECEIVE_ERROR,
        RequestFailure::tls(ErrorCode::TLS_CLIENT_CERTIFICATE_EXPIRED),
        RequestFailure::malformed(nak),
        RequestFailure::refused(nak),
    ];
    for failure in all {
        let words = failure.details;
        assert!(
            !words.is_empty() && words.len() <= MAX_ERROR_DETAILS,
            "{words}"
        );
        assert!(
            words.bytes().all(|b| b.is_ascii_graphic() || b == b' '),
            "{words}"
        );
    }
    assert_eq!(RequestFailure::malformed(nak).error, nak);
    assert_eq!(
        RequestFailure::tls(ErrorCode::TLS_CLIENT_CERTIFICATE_EXPIRED).error,
        (
            ErrorClass::COMMUNICATION,
            ErrorCode::TLS_CLIENT_CERTIFICATE_EXPIRED
        )
    );
}
