//! The pending-handshake table on its own (#2914): what a source is, the
//! order of the checks, and when a slot comes back.
use super::*;

fn peer(address: &str) -> SocketAddr {
    address.parse().unwrap()
}

fn table(per_source: usize, limit: usize) -> Arc<PendingHandshakes> {
    Arc::new(PendingHandshakes::new(per_source, limit))
}

fn take(table: &Arc<PendingHandshakes>, address: &str) -> Result<PendingSlot, PendingRefusal> {
    table
        .admit(peer(address), || Some(()))
        .map(|(slot, ())| slot)
}

#[test]
fn a_source_is_the_address_without_its_port() {
    let ip = |text: &str| text.parse::<IpAddr>().unwrap();
    assert_eq!(
        Source::of(ip("192.0.2.7")),
        Source::V4([192, 0, 2, 7].into())
    );
    // An IPv4-mapped IPv6 address is its IPv4 address.
    assert_eq!(
        Source::of(ip("::ffff:192.0.2.7")),
        Source::of(ip("192.0.2.7"))
    );
    assert_ne!(Source::of(ip("192.0.2.7")), Source::of(ip("192.0.2.8")));
    // IPv6 is grouped by /64: the host part does not matter, the prefix does.
    assert_eq!(
        Source::of(ip("2001:db8:1:2::1")),
        Source::of(ip("2001:db8:1:2:ffff:ffff:ffff:ffff"))
    );
    assert_ne!(
        Source::of(ip("2001:db8:1:2::1")),
        Source::of(ip("2001:db8:1:3::1"))
    );
    // The IPv4 address 0.0.0.1 and the IPv6 prefix ::/64 stay apart.
    assert_ne!(Source::of(ip("0.0.0.1")), Source::of(ip("::1")));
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
    let refused = table.admit(peer("192.0.2.7:2"), || {
        asked = true;
        Some(())
    });
    assert_eq!(refused.err(), Some(PendingRefusal::Source));
    assert!(!asked, "the room check ran for a source over its share");
    // The listener's own cap comes next, then the pending total.
    let refused = table.admit(peer("192.0.2.8:1"), || None::<()>);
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
