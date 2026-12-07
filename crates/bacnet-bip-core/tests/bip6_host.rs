//! The B/IPv6 neighbour state through its public API alone, as a host
//! drives it: waits by id, the drained counts, and the clock rule.

#![cfg(feature = "alloc")]

use core::net::{Ipv6Addr, SocketAddrV6};

use bacnet_bip_core::bip6::{
    Action, Bip6Vmac, Closed, Counters, Failure, Heard, Hold, Learn, Neighbours,
    RESOLUTION_INTERVAL, RESOLUTION_TIMEOUT, ResolutionId, Route, VirtualRoute,
};
use bacnet_bip_core::{Duration, Instant};

const OWN: Bip6Vmac = Bip6Vmac::new([0x00, 0x00, 0x0A]);
const PEER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD2]);
const OTHER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD3]);
const NPDU: &[u8] = &[0x01, 0x00, 0x10, 0x08];
const T0: Instant = Instant::from_secs(1_000);

fn addr(host: u16) -> SocketAddrV6 {
    let ip = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, host);
    SocketAddrV6::new(ip, 0xBAC0, 0, 0)
}

fn state() -> Neighbours {
    let mut state = Neighbours::new();
    state.set_own(Some(OWN));
    state
}

fn wait(state: &mut Neighbours, vmac: Bip6Vmac, now: Instant) -> ResolutionId {
    match state.route(vmac, NPDU, Hold::Wait, now, |_| true) {
        Route::Wait { id, .. } => id,
        route => panic!("expected to wait, got {route:?}"),
    }
}

fn actions(state: &mut Neighbours) -> Vec<Action> {
    core::iter::from_fn(|| match state.poll_action() {
        Action::Idle => None,
        action => Some(action),
    })
    .collect()
}

/// Every wait gets an id of its own, and each ends in an action that names
/// that id with that wait's answer: an address for a send, a VMAC for a
/// lookup, the reason for a failure. An ended wait is named once.
#[test]
fn each_wait_ends_once_under_its_own_id() {
    let mut state = state();
    let first = wait(&mut state, PEER, T0);
    let second = wait(&mut state, PEER, T0);
    let other = wait(&mut state, OTHER, T0);
    let VirtualRoute::Wait { id: lookup, wake } = state.resolve_virtual(addr(9), T0, |_| true)
    else {
        panic!("a lookup of an unknown address waits");
    };
    assert!(wake);
    let mut ids = [first, second, other, lookup];
    ids.sort();
    assert!(ids.windows(2).all(|pair| pair[0] != pair[1]), "{ids:?}");
    assert_eq!(state.poll_action(), Action::Idle, "nothing ended yet");

    let learned = state.learn(PEER, addr(4), Heard::Direct, T0);
    assert_eq!(learned.outcome, Learn::Bound);
    assert_eq!(
        actions(&mut state),
        [first, second].map(|id| Action::Resolved { id, addr: addr(4) })
    );

    state.virtual_answered(addr(9), Bip6Vmac::new([0x00, 0x00, 0x09]));
    let vmac = Bip6Vmac::new([0x00, 0x00, 0x09]);
    assert_eq!(
        actions(&mut state),
        [Action::VirtualResolved { id: lookup, vmac }]
    );

    state.poll(T0 + RESOLUTION_TIMEOUT);
    let reason = Failure::TimedOut;
    assert_eq!(actions(&mut state), [Action::Failed { id: other, reason }]);
    assert_eq!(state.poll_action(), Action::Idle);
}

/// A wait the host no longer holds frees its place when the next send to
/// the same VMAC asks, and is never named again. A stop names nobody: the
/// host drops what waits itself.
#[test]
fn a_wait_the_host_dropped_is_never_named_and_a_stop_names_nobody() {
    let mut state = state();
    let dropped = wait(&mut state, PEER, T0);
    let Route::Wait { id: kept, .. } = state.route(PEER, NPDU, Hold::Wait, T0, |id| id != dropped)
    else {
        panic!("a second send waits too");
    };
    state.learn(PEER, addr(4), Heard::Direct, T0);
    let resolved = Action::Resolved {
        id: kept,
        addr: addr(4),
    };
    assert_eq!(actions(&mut state), [resolved]);

    let _unanswered = wait(&mut state, OTHER, T0);
    state.clear();
    assert_eq!(state.poll_action(), Action::Idle);
    assert!(matches!(
        state.route(OTHER, NPDU, Hold::Wait, T0, |_| true),
        Route::Closed(Closed::Stopped)
    ));
    state.open();
    let _again = wait(&mut state, OTHER, T0);
}

/// The counts are drained: a take returns what was counted since the last
/// one and starts again from zero, and a look takes nothing.
#[test]
fn the_counts_are_drained() {
    let mut state = state();
    let _id = wait(&mut state, PEER, T0);
    assert_eq!(state.counters().resolutions_started, 1);
    let taken = state.take_counters();
    assert_eq!(taken.resolutions_started, 1);
    assert_eq!(state.counters(), Counters::default());

    state.poll(T0 + RESOLUTION_TIMEOUT);
    let taken = state.take_counters();
    assert_eq!(
        (taken.resolutions_started, taken.resolutions_timed_out),
        (0, 1)
    );
    assert_eq!(state.take_counters(), Counters::default());
}

/// A `now` earlier than the latest one seen is taken as that latest one: a
/// resolution started with a clock that stepped back ten seconds runs its
/// schedule from the latest instant, and does not fail at once as one ten
/// seconds old would.
#[test]
fn a_now_before_the_latest_is_taken_as_the_latest() {
    let mut state = state();
    let latest = T0 + Duration::from_secs(10);
    state.learn(OTHER, addr(5), Heard::Direct, latest);

    let id = wait(&mut state, PEER, T0);
    let due = state.poll(T0 + Duration::from_secs(1));
    assert_eq!(due.resolutions, [PEER], "the first request, not a failure");
    assert_eq!(due.next, Some(latest + RESOLUTION_INTERVAL));
    assert_eq!(state.poll_action(), Action::Idle);

    state.poll(latest + RESOLUTION_TIMEOUT);
    let reason = Failure::TimedOut;
    assert_eq!(actions(&mut state), [Action::Failed { id, reason }]);
}
