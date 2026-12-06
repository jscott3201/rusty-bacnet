//! The neighbour table's bounds (#2971) and what defends a binding (#2837):
//! who counts against which share, who may be evicted, and what a forwarded
//! message's carried address is worth.

use std::net::{Ipv6Addr, SocketAddrV6};
use std::time::Duration;

use tokio::time::Instant;

use super::binding_tests::{NPDU, WAIT, bound, counters};
use super::binding_tests::{OTHER, OWN, PEER, PORT, addr, claimant, local_ip, nth, on_file, secs};
use super::link::OnLink;
use super::resolve::{MAX_CHALLENGES_PER_CLAIMANT, Neighbours, RESOLUTION_TIMEOUT, Route};
use super::resolve_counters::ResolutionCounts;
use super::vmac_table::{
    BINDING_WINDOW, Evictions, Heard, Learn, MAX_PER_ADDRESS, MAX_PER_PREFIX,
    MAX_VMAC_TABLE_ENTRIES, VmacTable,
};

/// A table for a node on `2001:db8::/64`, the link of [`on_file`] and
/// [`claimant`].
fn table() -> VmacTable {
    let mut table = VmacTable::default();
    table.set_own(Some(OWN));
    table.set_on_link(OnLink::new([(local_ip(), 64)]));
    table
}

/// Host `host` of the off-link /64 numbered `prefix`. The hosts differ in
/// the first bits after the /64 as well as the last.
fn remote(prefix: u16, host: u32) -> SocketAddrV6 {
    let [high, low] = [(host >> 16) as u16, host as u16];
    let ip = Ipv6Addr::new(0x2001, 0xdb8, 0xbad, prefix, low, 0, high, low);
    SocketAddrV6::new(ip, PORT, 0, 0)
}

/// Fill `table` to its bound with peers heard directly at `at`, each in an
/// off-link /64 of its own, and return the first and last of them.
fn fill(table: &mut VmacTable, at: Instant) -> (usize, usize) {
    let room = MAX_VMAC_TABLE_ENTRIES - table.len();
    for n in 0..room {
        let learned = table.learn(nth(n), remote(n as u16, 1), Heard::Direct, at);
        assert_eq!(learned, Learn::Bound, "peer {n}");
    }
    assert_eq!(table.len(), MAX_VMAC_TABLE_ENTRIES);
    (0, room - 1)
}

/// #2837: an address a forwarded message carried is its sender's word. A
/// binding made from one defends nothing: the first datagram from the peer
/// itself, to this node or to a group, takes it at once, however often the
/// carried address was repeated. The other way round nothing moves.
#[test]
fn a_datagram_from_the_peer_takes_a_binding_known_only_from_a_forwarded_message() {
    let t0 = Instant::now();
    for heard in [Heard::Direct, Heard::Group] {
        let mut table = table();
        assert_eq!(
            table.learn(PEER, claimant(), Heard::Carried, t0),
            Learn::Bound
        );
        // Repeating the carried address defends nothing either.
        let again = t0 + secs(10);
        assert_eq!(
            table.learn(PEER, claimant(), Heard::Carried, again),
            Learn::Bound
        );
        let real = again + secs(1);
        assert_eq!(
            table.learn(PEER, on_file(), heard, real),
            Learn::Moved,
            "{heard:?}"
        );
        assert_eq!(table.lookup(PEER), Some(on_file()));
        assert_eq!(table.by_address(claimant()), None);
        // And now the carried address is refused.
        assert_eq!(
            table.learn(PEER, claimant(), Heard::Carried, real),
            Learn::Conflict(on_file())
        );
        assert_eq!(table.lookup(PEER), Some(on_file()));
        assert!(table.is_consistent());
    }
}

/// A binding is defended from the last datagram its address sent, not from
/// the last forwarded message that repeated it: a forwarder can't keep a
/// stale binding defended, nor keep the peer from being the next evicted.
#[test]
fn a_carried_address_never_extends_a_binding_s_defence() {
    let t0 = Instant::now();
    let mut table = table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    let late = t0 + BINDING_WINDOW - secs(1);
    assert_eq!(
        table.learn(PEER, on_file(), Heard::Carried, late),
        Learn::Bound
    );
    let quiet = t0 + BINDING_WINDOW;
    assert_eq!(
        table.learn(PEER, claimant(), Heard::Group, quiet),
        Learn::Moved
    );

    // The eviction order: the port heard directly longest ago goes first,
    // though a forwarded message named it last. A carried refresh also
    // leaves a peer among those heard directly.
    let mut table = self::table();
    let port = |n: usize| SocketAddrV6::new(*on_file().ip(), 1024 + n as u16, 0, 0);
    for n in 0..MAX_PER_ADDRESS {
        table.learn(nth(n), port(n), Heard::Direct, t0 + secs(n as u64));
    }
    let named = t0 + secs(60);
    assert_eq!(
        table.learn(nth(0), port(0), Heard::Carried, named),
        Learn::Bound
    );
    assert!(table.is_consistent(), "still ranked as heard directly");
    let after = t0 + BINDING_WINDOW;
    let newcomer = table.learn(PEER, port(MAX_PER_ADDRESS), Heard::Direct, after);
    assert_eq!(newcomer, Learn::Bound);
    assert_eq!(
        table.lookup(nth(0)),
        None,
        "the least recently heard directly"
    );
    assert_eq!(table.lookup(nth(1)), Some(port(1)));
    assert!(table.is_consistent());
}

/// #2971: one host sending from many ports holds [`MAX_PER_ADDRESS`]
/// entries and replaces only its own, and those only once they are no
/// longer defended; a peer elsewhere stays.
#[test]
fn a_flood_from_one_address_cannot_evict_a_peer_heard_directly() {
    let t0 = Instant::now();
    let mut table = table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    let flooder = |port: usize| SocketAddrV6::new(*claimant().ip(), 1024 + port as u16, 0, 0);
    for n in 0..5000usize {
        let learned = table.learn(nth(n), flooder(n), Heard::Direct, t0);
        let expected = if n < MAX_PER_ADDRESS {
            Learn::Bound
        } else {
            Learn::SourceFull
        };
        assert_eq!(learned, expected, "port {n}");
    }
    assert_eq!(table.len(), 1 + MAX_PER_ADDRESS);
    assert_eq!(table.evictions, Evictions::default());
    // Past the window its newest replace its oldest, and nobody else's.
    let later = t0 + BINDING_WINDOW;
    for n in 5000..5020usize {
        let expected = if n < 5000 + MAX_PER_ADDRESS {
            Learn::Bound
        } else {
            Learn::SourceFull
        };
        let learned = table.learn(nth(n), flooder(n), Heard::Direct, later);
        assert_eq!(learned, expected, "port {n}");
    }
    assert_eq!(table.len(), 1 + MAX_PER_ADDRESS);
    assert_eq!(table.lookup(PEER), Some(on_file()));
    assert_eq!(table.lookup(nth(5015)), Some(flooder(5015)));
    assert_eq!(table.lookup(nth(5016)), None);
    assert_eq!(table.evictions.per_source, MAX_PER_ADDRESS as u64);
    assert_eq!(table.evictions.full, 0);
    assert!(table.is_consistent());
}

/// #2971: a host off the link is usually given a whole /64, so its
/// addresses share one count, [`MAX_PER_PREFIX`], however many it sends
/// from; a second /64 has its own. Addresses on the link, link-local or in
/// the interface's prefix, count one by one.
#[test]
fn an_off_link_prefix_shares_one_count_and_on_link_addresses_count_singly() {
    let t0 = Instant::now();
    let mut table = table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    let mut bound = 0;
    for n in 0..5000usize {
        let learned = table.learn(nth(n), remote(1, n as u32 + 1), Heard::Direct, t0);
        bound += usize::from(learned == Learn::Bound);
        assert!(matches!(learned, Learn::Bound | Learn::SourceFull));
    }
    assert_eq!(bound, MAX_PER_PREFIX);
    assert_eq!(table.len(), 1 + MAX_PER_PREFIX);
    let other = table.learn(nth(9000), remote(2, 1), Heard::Direct, t0);
    assert_eq!(other, Learn::Bound, "another /64 has its own share");
    // So has one that differs only in its first bits.
    let far = Ipv6Addr::new(0x2a01, 0xdb8, 0xbad, 1, 0, 0, 0, 1);
    let far = table.learn(
        nth(9001),
        SocketAddrV6::new(far, PORT, 0, 0),
        Heard::Direct,
        t0,
    );
    assert_eq!(far, Learn::Bound);

    let before = table.len();
    let local = |n: usize| {
        let link_local = Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 1, n as u16);
        let in_prefix = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 1, n as u16);
        [link_local, in_prefix].map(|ip| SocketAddrV6::new(ip, PORT, 0, 3))
    };
    for n in 0..MAX_PER_ADDRESS * 4 {
        for (kind, peer) in local(n).into_iter().enumerate() {
            let vmac = nth(10_000 + 2 * n + kind);
            assert_eq!(table.learn(vmac, peer, Heard::Direct, t0), Learn::Bound);
        }
    }
    assert_eq!(table.len(), before + MAX_PER_ADDRESS * 8);
    assert_eq!(table.evictions, Evictions::default());
    assert!(table.is_consistent());
}

/// #2971, flood then claim: a full table gives no place to a newcomer
/// while every peer in it is defended, so fresh sources can't push out the
/// real peers and then bind one of their VMACs unopposed. Once a peer's
/// window has run out it may go, the one heard directly longest ago first.
#[test]
fn a_newcomer_never_evicts_a_peer_inside_its_defence_window() {
    let t0 = Instant::now();
    let mut table = table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    let (first, _) = fill(&mut table, t0 + secs(1));
    let flood = |table: &mut VmacTable, at: Instant, count: usize| {
        (0..count)
            .filter(|n| {
                let source = remote(0x8000 + *n as u16, 1);
                table.learn(nth(100_000 + n), source, Heard::Direct, at) == Learn::Bound
            })
            .count()
    };
    let within = t0 + BINDING_WINDOW - Duration::from_millis(1);
    assert_eq!(flood(&mut table, within, 5000), 0);
    assert_eq!(table.evictions, Evictions::default());
    assert_eq!(table.lookup(PEER), Some(on_file()));
    assert_eq!(
        table.learn(PEER, remote(0x7000, 1), Heard::Direct, within),
        Learn::Conflict(on_file()),
        "and its VMAC is still not to be had"
    );

    // PEER's window runs out first: it alone gives way.
    let quiet = t0 + BINDING_WINDOW;
    assert_eq!(flood(&mut table, quiet, 5000), 1);
    assert_eq!(table.lookup(PEER), None);
    assert_eq!(table.lookup(nth(first)), Some(remote(first as u16, 1)));
    assert_eq!(table.evictions.full, 1);
    assert_eq!(table.len(), MAX_VMAC_TABLE_ENTRIES);
    assert!(table.is_consistent());

    // A peer that keeps talking is never the one to go.
    let mut table = self::table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    fill(&mut table, t0 + secs(1));
    let talking = t0 + secs(200);
    table.learn(PEER, on_file(), Heard::Direct, talking);
    let later = t0 + BINDING_WINDOW + secs(1);
    assert_eq!(flood(&mut table, later, 5000), MAX_VMAC_TABLE_ENTRIES - 1);
    assert_eq!(table.lookup(PEER), Some(on_file()));
    assert_eq!(
        table.learn(PEER, remote(0x7000, 1), Heard::Direct, later),
        Learn::Conflict(on_file())
    );
    assert!(table.is_consistent());
}

/// A full table drops a peer never heard directly before any that was. A
/// carried address never pushes out a peer heard directly, so a flood of
/// forwarded messages, whose addresses their sender makes up, costs only
/// other carried entries.
#[test]
fn a_full_table_drops_carried_peers_first_and_carried_addresses_evict_no_direct_peer() {
    let t0 = Instant::now();
    let mut table = table();
    let carried = 2;
    for n in 0..carried {
        let learned = table.learn(
            nth(50_000 + n),
            remote(0x9000, n as u32),
            Heard::Carried,
            t0,
        );
        assert_eq!(learned, Learn::Bound);
    }
    let (first, _) = fill(&mut table, t0);
    // The oldest carried peer goes first, for either kind of newcomer, though
    // the direct peers are all still defended.
    let later = t0 + secs(1);
    assert_eq!(
        table.learn(PEER, on_file(), Heard::Direct, later),
        Learn::Bound
    );
    assert_eq!(table.lookup(nth(50_000)), None);
    assert_eq!(
        table.learn(OTHER, claimant(), Heard::Carried, later),
        Learn::Bound
    );
    assert_eq!(table.lookup(nth(50_001)), None);
    // Now the only carried peer is OTHER: a carried newcomer replaces it,
    // and with none left is refused, at any age of the direct peers.
    let third = nth(60_000);
    assert_eq!(
        table.learn(third, addr(0x77), Heard::Carried, later),
        Learn::Bound
    );
    assert_eq!(table.lookup(OTHER), None);
    table.learn(third, addr(0x77), Heard::Direct, later);
    let fourth = nth(60_001);
    let old = t0 + BINDING_WINDOW * 2;
    for at in [later, old] {
        assert_eq!(
            table.learn(fourth, addr(0x78), Heard::Carried, at),
            Learn::Full
        );
    }
    assert_eq!(table.len(), MAX_VMAC_TABLE_ENTRIES);
    assert_eq!(table.lookup(nth(first)), Some(remote(first as u16, 1)));
    assert_eq!(table.evictions.full, 3);
    assert!(table.is_consistent());
}

/// A peer the table has no room for is counted, and a send waiting for its
/// address still gets it: the answer came from where it was asked. An
/// address a forwarded message carried is nobody's answer, and completes
/// nothing.
#[test]
fn a_peer_refused_for_want_of_room_still_completes_a_resolution() {
    let counts = ResolutionCounts::default();
    let t0 = Instant::now();
    let mut state = Neighbours::default();
    state.table.set_own(Some(OWN));
    fill(&mut state.table, t0);
    let route = state.route(PEER, NPDU, WAIT, t0, &counts);
    assert!(matches!(route, Route::Wait { .. }), "{route:?}");
    assert_eq!(state.resolving(), 1);
    let learned = state.learn(PEER, on_file(), Heard::Direct, t0, &counts);
    assert_eq!(learned.outcome, Learn::Full);
    assert_eq!(state.table.lookup(PEER), None);
    assert_eq!(state.resolving(), 0);
    let route = state.route(OTHER, NPDU, WAIT, t0, &counts);
    assert!(matches!(route, Route::Wait { .. }), "{route:?}");
    let carried = state.learn(OTHER, claimant(), Heard::Carried, t0, &counts);
    assert_eq!((carried.outcome, carried.wake), (Learn::Full, false));
    assert_eq!(state.resolving(), 1, "still waiting for the peer itself");
    let snapshot = counts.snapshot();
    assert_eq!(snapshot.peers_refused, 2);
    assert_eq!(snapshot.carried_addresses_refused, 0);
    assert_eq!(snapshot.peers_evicted, 0);
}

/// One claimant's source may have [`MAX_CHALLENGES_PER_CLAIMANT`] checks
/// running, so a host that claims many VMACs can't hold every check and
/// keep a device that really moved from being followed. A claim past the
/// share takes no place and leaves the binding's hold-off alone: another
/// claimant's check of the same binding starts at once. Off the link the
/// share is the /64's.
#[test]
fn one_claimant_cannot_hold_more_than_its_share_of_the_checks() {
    let counts = ResolutionCounts::default();
    let t0 = Instant::now();
    let mut state = bound(t0, &counts);
    let peers = MAX_CHALLENGES_PER_CLAIMANT + 4;
    for n in 0..peers {
        state.learn(nth(n), addr(0x100 + n as u16), Heard::Direct, t0, &counts);
    }
    let at = t0 + secs(1);
    for n in 0..=MAX_CHALLENGES_PER_CLAIMANT {
        let claim = state.learn(nth(n), claimant(), Heard::Direct, at, &counts);
        assert_eq!(claim.outcome, Learn::Conflict(addr(0x100 + n as u16)));
        assert_eq!(claim.wake, n < MAX_CHALLENGES_PER_CLAIMANT, "claim {n}");
    }
    assert_eq!(state.challenging(), MAX_CHALLENGES_PER_CLAIMANT);
    let last = nth(MAX_CHALLENGES_PER_CLAIMANT);
    let other = state.learn(last, addr(0x67), Heard::Direct, at, &counts);
    assert!(
        other.wake,
        "a second claimant's check of that binding starts"
    );

    // Two addresses of one off-link /64 are one claimant.
    let next = MAX_CHALLENGES_PER_CLAIMANT + 1;
    for (host, n) in (next..peers).enumerate() {
        let claim = state.learn(nth(n), remote(7, host as u32), Heard::Direct, at, &counts);
        assert_eq!(
            claim.wake,
            host < MAX_CHALLENGES_PER_CLAIMANT,
            "host {host}"
        );
    }
    assert_eq!(
        counts.snapshot(),
        counters(|c| {
            c.binding_conflicts = 1 + peers as u64;
            c.binding_challenges_started = 1 + 2 * MAX_CHALLENGES_PER_CLAIMANT as u64;
            c.binding_challenges_limited_per_claimant = 2;
        })
    );
}

/// A check nothing answered moves the binding to the claimant, unless the
/// claimant's own source holds its share by then: the VMAC is forgotten,
/// and the refusal counted, not a move.
#[test]
fn a_binding_cannot_move_to_a_source_that_holds_its_share() {
    let counts = ResolutionCounts::default();
    let t0 = Instant::now();
    let mut state = bound(t0, &counts);
    let at = t0 + secs(5);
    assert!(
        state
            .learn(PEER, claimant(), Heard::Direct, at, &counts)
            .wake
    );
    let port = |n: usize| SocketAddrV6::new(*claimant().ip(), 1024 + n as u16, 0, 0);
    for n in 0..MAX_PER_ADDRESS {
        let learned = state.learn(nth(n), port(n), Heard::Direct, at + secs(1), &counts);
        assert_eq!(learned.outcome, Learn::Bound);
    }
    state.poll(at + RESOLUTION_TIMEOUT, &counts);
    assert_eq!(state.table.lookup(PEER), None);
    assert_eq!(state.challenging(), 0);
    assert_eq!(state.table.len(), MAX_PER_ADDRESS);
    assert!(state.table.is_consistent());
    assert_eq!(
        counts.snapshot(),
        counters(|c| {
            c.binding_conflicts = 1;
            c.binding_challenges_started = 1;
            c.peers_refused_per_source = 1;
        })
    );
}

/// A send's resolution completes on an answer from a peer the table
/// refuses because its source holds its share: the peer is not learned,
/// but this node asked, and the answer frees the resolution.
#[test]
fn an_answer_from_a_source_over_its_share_completes_a_resolution() {
    let counts = ResolutionCounts::default();
    let t0 = Instant::now();
    let mut state = bound(t0, &counts);
    let port = |n: usize| SocketAddrV6::new(*claimant().ip(), 1024 + n as u16, 0, 0);
    for n in 0..MAX_PER_ADDRESS {
        state.learn(nth(n), port(n), Heard::Direct, t0, &counts);
    }
    let route = state.route(OTHER, NPDU, WAIT, t0, &counts);
    assert!(matches!(route, Route::Wait { .. }), "{route:?}");
    assert_eq!(state.resolving(), 1);
    let answer = state.learn(OTHER, claimant(), Heard::Direct, t0, &counts);
    assert_eq!(answer.outcome, Learn::SourceFull);
    assert_eq!(state.resolving(), 0);
    assert_eq!(state.table.lookup(OTHER), None);
    assert_eq!(counts.snapshot().resolutions_resolved, 1);
    assert_eq!(counts.snapshot().peers_refused_per_source, 1);
}

/// A start's prefixes replace the old ones, and the table starts empty
/// under them: peers counted by other prefixes are not carried over.
#[test]
fn setting_the_link_prefixes_empties_the_table() {
    let t0 = Instant::now();
    let mut table = table();
    table.learn(PEER, on_file(), Heard::Direct, t0);
    table.learn(OTHER, remote(1, 1), Heard::Carried, t0);
    table.set_on_link(OnLink::default());
    assert_eq!(table.len(), 0);
    assert_eq!(table.lookup(PEER), None);
    assert!(table.is_consistent());
    assert_eq!(
        table.learn(PEER, claimant(), Heard::Direct, t0),
        Learn::Bound
    );
    assert_eq!(table.by_address(claimant()), Some(PEER));
    assert!(table.is_consistent());
}
