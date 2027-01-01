//! What binds a peer's VMAC to its address, and what it takes to move that
//! binding (#2837), with the table's bounds against a flood (#2971): the
//! table and its checks as plain state stepped through explicit instants.
//! The hosted transport tests the receive path and the driver over it.

use core::net::{Ipv6Addr, SocketAddrV6};

use bacnet_time::{Duration, Instant};

use super::Bip6Vmac;
use super::neighbours::{
    Hold, MAX_CHALLENGES, MAX_RESOLVING, RESOLUTION_ATTEMPTS, RESOLUTION_TIMEOUT,
};
use super::table::{BINDING_WINDOW, CHALLENGE_HOLDOFF, Heard, Learn, OnLink};
use super::testing::{
    Host as Neighbours, ResolutionCounts, Route, T0, Totals as Bip6ResolutionCounters,
};

pub(super) const OWN: Bip6Vmac = Bip6Vmac::new([0x00, 0x00, 0x0A]);
pub(super) const PEER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD2]);
pub(super) const OTHER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD3]);
pub(super) const NPDU: &[u8] = &[0x01, 0x00, 0x10, 0x08];
pub(super) const WAIT: Hold = Hold::Wait;
pub(super) const PORT: u16 = 0xBAC0;

pub(super) fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The address of host `host` on the link, at the BACnet port.
pub(super) fn addr(host: u16) -> SocketAddrV6 {
    SocketAddrV6::new(
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, host),
        PORT,
        0,
        0,
    )
}

/// Where the peer really is, and where a claimant says it is.
pub(super) fn on_file() -> SocketAddrV6 {
    addr(0x20)
}

pub(super) fn claimant() -> SocketAddrV6 {
    addr(0x66)
}

pub(super) fn local_ip() -> Ipv6Addr {
    *addr(0x10).ip()
}

/// The `n`th VMAC of a run of distinct ones, all different from the named.
pub(super) fn nth(n: usize) -> Bip6Vmac {
    let [_, high, middle, low] = (0x10_0000 + n as u32).to_be_bytes();
    Bip6Vmac::new([high, middle, low])
}

/// The state of a running node whose VMAC is [`OWN`], which has heard
/// [`PEER`] at [`on_file`] at `t0`. Its link is `2001:db8::/64`, so each of
/// the tests' addresses is a source of its own.
pub(super) fn bound(t0: Instant, counts: &ResolutionCounts) -> Neighbours {
    let mut state = Neighbours::default();
    state.table.set_own(Some(OWN));
    let link = OnLink::new([(local_ip(), 64)]);
    state.table.set_on_link(link);
    let learned = state.learn(PEER, on_file(), Heard::Direct, t0, counts);
    assert_eq!(learned.outcome, Learn::Bound);
    state
}

pub(super) fn counters(set: impl FnOnce(&mut Bip6ResolutionCounters)) -> Bip6ResolutionCounters {
    let mut counters = Bip6ResolutionCounters::default();
    set(&mut counters);
    counters
}

/// Where a send to [`PEER`] goes now.
fn sends_to(state: &mut Neighbours, now: Instant, counts: &ResolutionCounts) -> SocketAddrV6 {
    match state.route(PEER, NPDU, WAIT, now, counts) {
        Route::Send { addr, .. } => addr,
        route => panic!("a send to a bound peer goes out, not {route:?}"),
    }
}

/// A datagram to this node from another address under a bound VMAC moves
/// nothing: the claim is refused and counted, sends keep going to the
/// address on file, and that address is asked. An answer from it ends the
/// check with the binding where it was.
#[test]
fn a_claim_from_another_address_does_not_move_a_binding_its_holder_defends() {
    let counts = ResolutionCounts::default();
    let t0 = T0;
    let mut state = bound(t0, &counts);
    let at = t0 + secs(5);
    let learned = state.learn(PEER, claimant(), Heard::Direct, at, &counts);
    assert_eq!(learned.outcome, Learn::Conflict(on_file()));
    assert!(learned.wake, "the driver has a query to send");
    assert_eq!(state.table.lookup(PEER), Some(on_file()));
    assert_eq!(sends_to(&mut state, at, &counts), on_file());
    // The query goes to the address on file, never to the group.
    let polled = state.poll(at, &counts);
    assert_eq!(polled.challenges, [on_file()]);
    assert!(polled.resolutions.is_empty() && polled.revalidations.is_empty());

    let answered = at + Duration::from_millis(20);
    let learned = state.learn(PEER, on_file(), Heard::Direct, answered, &counts);
    assert_eq!(learned.outcome, Learn::Bound);
    assert_eq!(state.challenging(), 0);
    let later = state.poll(at + RESOLUTION_TIMEOUT, &counts);
    assert!(later.challenges.is_empty() && later.next.is_none());
    assert_eq!(state.table.lookup(PEER), Some(on_file()));
    assert_eq!(
        counts.snapshot(),
        counters(|c| {
            c.binding_conflicts = 1;
            c.binding_challenges_started = 1;
        })
    );
}

/// A peer that really moved is bound to its new address once the old one
/// has stayed silent through the whole check: three queries a second apart,
/// then the move, three seconds after its first datagram. Until then sends
/// go to the address on file.
#[test]
fn a_peer_that_moved_is_rebound_after_its_old_address_stays_silent() {
    let counts = ResolutionCounts::default();
    let t0 = T0;
    let mut state = bound(t0, &counts);
    let at = t0 + secs(5);
    state.learn(PEER, claimant(), Heard::Direct, at, &counts);
    let mut queries = 0;
    for second in 0..3 {
        let now = at + secs(second);
        let polled = state.poll(now, &counts);
        assert_eq!(polled.challenges, [on_file()], "second {second}");
        queries += polled.challenges.len();
        assert_eq!(sends_to(&mut state, now, &counts), on_file());
        // The peer's retries change nothing but the count.
        let again = state.learn(PEER, claimant(), Heard::Direct, now, &counts);
        assert_eq!(
            (again.outcome, again.wake),
            (Learn::Conflict(on_file()), false)
        );
    }
    assert_eq!(queries, RESOLUTION_ATTEMPTS as usize);
    let before = at + RESOLUTION_TIMEOUT - Duration::from_millis(1);
    assert!(state.poll(before, &counts).challenges.is_empty());
    assert_eq!(state.table.lookup(PEER), Some(on_file()));

    let moved = at + RESOLUTION_TIMEOUT;
    state.poll(moved, &counts);
    assert_eq!(state.table.lookup(PEER), Some(claimant()));
    assert_eq!(state.table.by_address(on_file()), None);
    assert_eq!(sends_to(&mut state, moved, &counts), claimant());
    assert_eq!(state.challenging(), 0);
    assert!(state.table.is_consistent());
    assert_eq!(
        counts.snapshot(),
        counters(|c| {
            c.binding_conflicts = 4;
            c.binding_challenges_started = 1;
            c.binding_challenges_limited = 3;
            c.bindings_moved = 1;
        })
    );
}

/// A datagram to a group and an address carried in a forwarded message
/// never move a binding heard within the window, and start no check either:
/// one forged datagram to the group would start one in every node. They
/// mark the binding, so this node's next send to the peer checks it.
#[test]
fn a_group_datagram_and_a_forwarded_address_never_move_a_binding() {
    for heard in [Heard::Group, Heard::Carried] {
        let counts = ResolutionCounts::default();
        let t0 = T0;
        let mut state = bound(t0, &counts);
        let at = t0 + secs(5);
        let learned = state.learn(PEER, claimant(), heard, at, &counts);
        assert_eq!(
            (learned.outcome, learned.wake),
            (Learn::Conflict(on_file()), false),
            "{heard:?}"
        );
        assert_eq!(state.challenging(), 0, "{heard:?}");
        assert!(state.poll(at, &counts).challenges.is_empty());
        assert_eq!(state.table.lookup(PEER), Some(on_file()));
        // The next send still goes to the address on file, and checks it.
        let route = state.route(PEER, NPDU, WAIT, at, &counts);
        assert!(
            matches!(route, Route::Send { addr, wake: true } if addr == on_file()),
            "{heard:?}: {route:?}"
        );
        assert_eq!(state.poll(at, &counts).revalidations, [on_file()]);
        assert_eq!(
            counts.snapshot(),
            counters(|c| c.binding_conflicts = 1),
            "{heard:?}"
        );
    }
}

/// A forwarded message never moves a binding however long the peer has been
/// quiet, and never takes an address that belongs to another VMAC. A
/// datagram to this node under a quiet peer's VMAC moves nothing at once
/// either: the address on file spoke for the VMAC once, so it is asked
/// first, as inside the window. Only a datagram to a group moves a quiet
/// binding at once, since it can start no check and a node that only
/// listens must not lose a peer that moved.
#[test]
fn a_quiet_binding_is_checked_on_a_unicast_claim_and_moves_on_a_group_one() {
    let counts = ResolutionCounts::default();
    let t0 = T0;
    let mut state = bound(t0, &counts);
    let quiet = t0 + BINDING_WINDOW;
    let carried = state.learn(PEER, claimant(), Heard::Carried, quiet, &counts);
    assert_eq!(carried.outcome, Learn::Conflict(on_file()));
    let taken = state.learn(OTHER, on_file(), Heard::Carried, quiet, &counts);
    assert_eq!(taken.outcome, Learn::Taken);
    assert_eq!(state.table.lookup(PEER), Some(on_file()));
    assert_eq!(state.table.lookup(OTHER), None);
    assert_eq!(counts.snapshot().carried_addresses_refused, 1);

    for at in [quiet, t0 + BINDING_WINDOW.saturating_mul(100)] {
        let counts = ResolutionCounts::default();
        let mut state = bound(t0, &counts);
        let claim = state.learn(PEER, claimant(), Heard::Direct, at, &counts);
        assert_eq!(
            (claim.outcome, claim.wake),
            (Learn::Conflict(on_file()), true)
        );
        assert_eq!(state.poll(at, &counts).challenges, [on_file()]);
        assert_eq!(state.table.lookup(PEER), Some(on_file()));
        // Unanswered, the binding moves three seconds on, not before.
        state.poll(at + RESOLUTION_TIMEOUT - Duration::from_millis(1), &counts);
        assert_eq!(state.table.lookup(PEER), Some(on_file()));
        state.poll(at + RESOLUTION_TIMEOUT, &counts);
        assert_eq!(state.table.lookup(PEER), Some(claimant()));
        assert_eq!(counts.snapshot().bindings_moved, 1);
    }

    let counts = ResolutionCounts::default();
    let within = quiet - Duration::from_millis(1);
    let mut state = bound(t0, &counts);
    let refused = state.learn(PEER, claimant(), Heard::Group, within, &counts);
    assert_eq!(refused.outcome, Learn::Conflict(on_file()));
    let moved = state.learn(PEER, claimant(), Heard::Group, quiet, &counts);
    assert_eq!((moved.outcome, moved.wake), (Learn::Moved, false));
    assert_eq!(state.table.lookup(PEER), Some(claimant()));
    assert!(state.table.is_consistent());
    assert_eq!(counts.snapshot().bindings_moved, 1);
    assert_eq!(counts.snapshot().binding_conflicts, 1);
}

/// A check ends when the binding it asks about is gone: here the node at
/// the address on file starts naming itself by another VMAC. The claimant
/// is not bound by a check of an address that no longer holds the VMAC.
#[test]
fn a_check_ends_when_its_binding_is_gone() {
    let counts = ResolutionCounts::default();
    let t0 = T0;
    let mut state = bound(t0, &counts);
    let at = t0 + secs(5);
    state.learn(PEER, claimant(), Heard::Direct, at, &counts);
    assert_eq!(state.poll(at, &counts).challenges, [on_file()]);
    let renamed = state.learn(OTHER, on_file(), Heard::Direct, at + secs(1), &counts);
    assert_eq!(renamed.outcome, Learn::Bound);
    assert_eq!(state.table.lookup(PEER), None);
    let polled = state.poll(at + secs(1), &counts);
    assert!(polled.challenges.is_empty(), "{polled:?}");
    assert_eq!(state.challenging(), 0);
    state.poll(at + RESOLUTION_TIMEOUT, &counts);
    assert_eq!(state.table.lookup(PEER), None);
    assert_eq!(state.table.lookup(OTHER), Some(on_file()));
    assert_eq!(counts.snapshot().bindings_moved, 0);
}

/// The checks are bounded, so the defence is no flood of its own: one per
/// VMAC, [`MAX_CHALLENGES`] at once, and after one check of a binding none
/// for [`CHALLENGE_HOLDOFF`]. They have their own bound, so a send's
/// resolution still finds room. One forged datagram draws at most three
/// queries.
#[test]
fn the_checks_of_contested_bindings_are_bounded() {
    let counts = ResolutionCounts::default();
    let t0 = T0;
    let mut state = bound(t0, &counts);
    let extra = 5;
    for n in 0..MAX_CHALLENGES + extra {
        state.learn(nth(n), addr(0x100 + n as u16), Heard::Direct, t0, &counts);
    }
    let at = t0 + secs(1);
    for n in 0..MAX_CHALLENGES + extra {
        let claim = addr(0x1000 + n as u16);
        let learned = state.learn(nth(n), claim, Heard::Direct, at, &counts);
        assert_eq!(learned.wake, n < MAX_CHALLENGES, "claim {n}");
    }
    assert_eq!(state.challenging(), MAX_CHALLENGES);
    assert_eq!(state.poll(at, &counts).challenges.len(), MAX_CHALLENGES);
    assert_eq!(
        counts.snapshot().binding_challenges_limited,
        extra as u64,
        "the claims past the bound start nothing"
    );
    // A send to a VMAC the table lacks still resolves: its own bound.
    assert_eq!(state.resolving(), 0);
    let unknown = Bip6Vmac::new([0x00, 0x09, 0x09]);
    for n in 0..MAX_RESOLVING {
        let route = state.route(nth(0x1000 + n), NPDU, WAIT, at, &counts);
        assert!(matches!(route, Route::Wait { .. }), "{route:?}");
    }
    assert!(matches!(
        state.route(unknown, NPDU, WAIT, at, &counts),
        Route::Full(_)
    ));

    // One VMAC, answered each time: no second check within the hold-off.
    let counts = ResolutionCounts::default();
    let mut state = bound(t0, &counts);
    assert!(
        state
            .learn(PEER, claimant(), Heard::Direct, at, &counts)
            .wake
    );
    assert_eq!(state.poll(at, &counts).challenges, [on_file()]);
    state.learn(PEER, on_file(), Heard::Direct, at, &counts);
    let held = at + CHALLENGE_HOLDOFF - Duration::from_millis(1);
    assert!(
        !state
            .learn(PEER, claimant(), Heard::Direct, held, &counts)
            .wake
    );
    assert!(state.poll(held, &counts).challenges.is_empty());
    let free = at + CHALLENGE_HOLDOFF;
    assert!(
        state
            .learn(PEER, claimant(), Heard::Direct, free, &counts)
            .wake
    );
    assert_eq!(counts.snapshot().binding_challenges_started, 2);
    assert_eq!(counts.snapshot().binding_challenges_limited, 1);
}
