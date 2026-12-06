//! The pending-handshake table on its own (#2914): what a source is, the
//! order of the checks, and when a slot comes back.
use super::*;

fn peer(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

/// A table with a hard cap per source, as a direct listener keeps.
fn table(per_source: usize, limit: usize) -> Arc<PendingHandshakes> {
    Arc::new(PendingHandshakes::new(per_source, limit, 0))
}

fn take(table: &Arc<PendingHandshakes>, address: &str) -> Result<PendingSlot, PendingRefusal> {
    table
        .admit((peer(address), None), || Some(()))
        .map(|(slot, ())| slot)
}

#[test]
fn a_source_is_the_address_without_its_port() {
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    assert_eq!(
        Source::of(ip("192.0.2.7"), None),
        Source::V4([192, 0, 2, 7].into())
    );
    // An IPv4-mapped IPv6 address is its IPv4 address.
    assert_eq!(
        Source::of(ip("::ffff:192.0.2.7"), None),
        Source::of(ip("192.0.2.7"), None)
    );
    assert_ne!(
        Source::of(ip("192.0.2.7"), None),
        Source::of(ip("192.0.2.8"), None)
    );
    // IPv6 is grouped by /64: the host part does not matter, the prefix does.
    assert_eq!(
        Source::of(ip("2001:db8:1:2::1"), None),
        Source::of(ip("2001:db8:1:2:ffff:ffff:ffff:ffff"), None)
    );
    assert_ne!(
        Source::of(ip("2001:db8:1:2::1"), None),
        Source::of(ip("2001:db8:1:3::1"), None)
    );
    // The IPv4 address 0.0.0.1 and the IPv6 prefix ::/64 stay apart.
    assert_ne!(Source::of(ip("0.0.0.1"), None), Source::of(ip("::1"), None));
}

#[test]
fn one_source_is_capped_by_address_whatever_its_ports() {
    let table = table(2, 16);
    let _first = take(&table, "192.0.2.7:40000").unwrap();
    let _second = take(&table, "[::ffff:192.0.2.7]:40001").unwrap();
    assert_eq!(
        take(&table, "192.0.2.7:40002").unwrap_err(),
        PendingRefusal::Source
    );
    let _other = take(&table, "192.0.2.8:40000").unwrap();
    let _v6 = take(&table, "[2001:db8::1]:40000").unwrap();
    let _same_64 = take(&table, "[2001:db8::2]:40000").unwrap();
    assert_eq!(
        take(&table, "[2001:db8::3]:40000").unwrap_err(),
        PendingRefusal::Source
    );
    assert_eq!((table.total(), table.sources()), (5, 3));
}

#[test]
fn the_source_is_checked_first_and_a_refusal_takes_nothing() {
    let table = table(1, 2);
    let _held = take(&table, "192.0.2.7:1").unwrap();
    let mut asked = false;
    let refused = table.admit((peer("192.0.2.7:2"), None), || {
        asked = true;
        Some(())
    });
    assert_eq!(refused.err(), Some(PendingRefusal::Source));
    assert!(!asked, "the room check ran for a source over its share");
    // The listener's own cap comes next, then the pending total.
    let refused = table.admit((peer("192.0.2.8:1"), None), || None::<()>);
    assert_eq!(refused.err(), Some(PendingRefusal::Total));
    let _second = take(&table, "192.0.2.8:1").unwrap();
    assert_eq!(
        take(&table, "192.0.2.9:1").unwrap_err(),
        PendingRefusal::Pending
    );
    assert_eq!((table.total(), table.sources()), (2, 2));
}

#[test]
fn a_slot_comes_back_once_by_release_or_drop() {
    let table = table(1, 4);
    let slot = take(&table, "192.0.2.7:1").unwrap();
    slot.release();
    assert_eq!((table.total(), table.sources()), (0, 0));
    let again = take(&table, "192.0.2.7:2").unwrap();
    // The first slot's drop after its release gives nothing back twice.
    drop(slot);
    assert_eq!(table.total(), 1);
    assert_eq!(
        take(&table, "192.0.2.7:3").unwrap_err(),
        PendingRefusal::Source
    );
    drop(again);
    assert_eq!((table.total(), table.sources()), (0, 0));
}

#[test]
fn the_test_alias_moves_one_port_to_another_source() {
    let table = table(1, 4);
    table.alias(5000, "192.0.2.50".parse().unwrap());
    let _loopback = take(&table, "127.0.0.1:4999").unwrap();
    let _aliased = take(&table, "127.0.0.1:5000").unwrap();
    assert_eq!(table.sources(), 2);
}

#[test]
fn an_on_link_ipv6_peer_is_its_own_source() {
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    let local = Some(ip("2001:db8:1:2::10"));
    let source = |text: &str| Source::of(ip(text), local);
    // Two link-local peers are two sources, whatever the local address.
    assert_ne!(source("fe80::1"), source("fe80::2"));
    assert_ne!(
        Source::of(ip("fe80::1"), None),
        Source::of(ip("fe80::2"), None)
    );
    assert_ne!(source("febf::1"), source("febf::2"), "all of fe80::/10");
    // Two peers in the listener's own /64 are two sources.
    assert_ne!(source("2001:db8:1:2::1"), source("2001:db8:1:2::2"));
    // Two off-link peers in one foreign /64 are one source.
    assert_eq!(source("2001:db8:9:9::1"), source("2001:db8:9:9::2"));
    // An IPv4-mapped IPv6 address is still its IPv4 address.
    assert_eq!(
        source("::ffff:192.0.2.7"),
        Source::V4([192, 0, 2, 7].into())
    );
    // An IPv4 or unspecified local address puts no IPv6 peer on-link.
    for local in [ip("192.0.2.1"), ip("::")] {
        assert_eq!(
            Source::of(ip("2001:db8:1:2::1"), Some(local)),
            Source::of(ip("2001:db8:1:2::2"), Some(local))
        );
    }
}

#[test]
fn on_link_peers_take_their_shares_one_by_one() {
    let table = table(1, 8);
    let local = Some("2001:db8:1:2::10".parse().unwrap());
    let take = |address: &str| {
        table
            .admit((peer(address), local), || Some(()))
            .map(|(slot, ())| slot)
    };
    let _a = take("[fe80::1]:1").unwrap();
    let _b = take("[fe80::2]:1").unwrap();
    let _c = take("[2001:db8:1:2::1]:1").unwrap();
    let _d = take("[2001:db8:1:2::2]:1").unwrap();
    let _e = take("[2001:db8:9:9::1]:1").unwrap();
    assert_eq!(
        take("[2001:db8:9:9::2]:1").unwrap_err(),
        PendingRefusal::Source
    );
    assert_eq!(take("[fe80::1]:2").unwrap_err(), PendingRefusal::Source);
    assert_eq!((table.total(), table.sources()), (5, 5));
}

#[test]
fn a_soft_cap_applies_only_from_its_threshold() {
    // One per source once three are pending, as a hub with a handshake cap
    // of six keeps it.
    let table = Arc::new(PendingHandshakes::new(1, 6, 3));
    // Below the threshold a burst from one source is admitted.
    let burst: Vec<_> = (1..=3)
        .map(|port| take(&table, &format!("192.0.2.7:{port}")).unwrap())
        .collect();
    // From it, a source over its share is refused and takes nothing...
    assert_eq!(
        take(&table, "192.0.2.7:4").unwrap_err(),
        PendingRefusal::Source
    );
    // ...and another source gets its share, but no more.
    let _other = take(&table, "192.0.2.8:1").unwrap();
    assert_eq!(
        take(&table, "192.0.2.8:2").unwrap_err(),
        PendingRefusal::Source
    );
    assert_eq!(table.total(), 4);
    // Back under the threshold, the burst's source is admitted again.
    drop(burst);
    let _again = take(&table, "192.0.2.7:5").unwrap();
    let _more = take(&table, "192.0.2.7:6").unwrap();
    assert_eq!(table.total(), 3);
}
