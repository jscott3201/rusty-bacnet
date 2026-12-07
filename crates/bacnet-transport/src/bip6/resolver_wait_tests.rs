//! The resolver as the host of `bacnet-bip-core`'s neighbour state (#2995):
//! each wait's sender is kept under the id the state gave it and gets that
//! wait's answer and no other; a wait that gave up is forgotten when the
//! state asks; and the state runs on Tokio's time, exactly.

use std::net::{Ipv6Addr, SocketAddrV6};
use std::time::Duration;

use bacnet_bip_core::bip6::{Failure, Heard, Learn, RESOLUTION_INTERVAL};
use tokio::sync::oneshot::error::TryRecvError;

use super::resolver::{Looked, Resolver, Routed};
use super::{Bip6Vmac, UnresolvedSend};

const OWN: Bip6Vmac = Bip6Vmac::new([0x00, 0x00, 0x0A]);
const NPDU: &[u8] = &[0x01, 0x00, 0x10, 0x08];

fn vmac(n: u8) -> Bip6Vmac {
    Bip6Vmac::new([0x00, 0x10, n])
}

fn addr(host: u16) -> SocketAddrV6 {
    let ip = Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, host);
    SocketAddrV6::new(ip, 0xBAC0, 0, 0)
}

type SendRx = tokio::sync::oneshot::Receiver<Result<SocketAddrV6, Failure>>;
type LookupRx = tokio::sync::oneshot::Receiver<Result<Bip6Vmac, Failure>>;

fn send_wait(resolver: &Resolver, to: Bip6Vmac) -> SendRx {
    match resolver.route(to, NPDU, UnresolvedSend::Wait) {
        Routed::Wait { rx, .. } => rx,
        _ => panic!("a send to an unknown VMAC waits"),
    }
}

fn lookup_wait(resolver: &Resolver, peer: SocketAddrV6) -> LookupRx {
    match resolver.look_up(peer) {
        Looked::Wait { rx, .. } => rx,
        _ => panic!("a lookup of an unknown address waits"),
    }
}

/// Sends wait on three VMACs, two of them on the same one, and a lookup on
/// an address, all at once. Each ends with its own answer when that answer
/// comes, in an order that is not the order they started in, and the others
/// stay waiting meanwhile.
#[tokio::test(start_paused = true)]
async fn each_wait_ends_with_its_own_answer_and_no_other() {
    let resolver = Resolver::with_own(OWN);
    let mut first = send_wait(&resolver, vmac(1));
    let mut second = send_wait(&resolver, vmac(2));
    let mut second_again = send_wait(&resolver, vmac(2));
    let mut third = send_wait(&resolver, vmac(3));
    let mut lookup = lookup_wait(&resolver, addr(9));
    assert_eq!(resolver.waiting(), 5);

    assert_eq!(
        resolver.learn(vmac(2), addr(2), Heard::Direct),
        Learn::Bound
    );
    assert_eq!(second.try_recv(), Ok(Ok(addr(2))));
    assert_eq!(second_again.try_recv(), Ok(Ok(addr(2))));
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(third.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(lookup.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(resolver.waiting(), 3);

    resolver.virtual_answered(addr(9), vmac(9));
    assert_eq!(lookup.try_recv(), Ok(Ok(vmac(9))));
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(third.try_recv(), Err(TryRecvError::Empty));

    resolver.learn(vmac(3), addr(3), Heard::Direct);
    assert_eq!(third.try_recv(), Ok(Ok(addr(3))));
    assert_eq!(first.try_recv(), Err(TryRecvError::Empty));

    // The last one times out: the driver's poll, three seconds on.
    tokio::time::advance(Duration::from_secs(3)).await;
    resolver.poll();
    assert_eq!(first.try_recv(), Ok(Err(Failure::TimedOut)));
    assert_eq!(resolver.waiting(), 0, "no sender outlives its wait");
}

/// A send that gave up keeps its sender only until the state asks about
/// it, at the next send to the same VMAC; a stop drops every sender, which
/// is how the waits it ends learn of it.
#[tokio::test(start_paused = true)]
async fn a_wait_that_gave_up_is_forgotten_and_a_stop_drops_the_rest() {
    let resolver = Resolver::with_own(OWN);
    let gave_up = send_wait(&resolver, vmac(1));
    let gave_up_lookup = lookup_wait(&resolver, addr(9));
    let mut other = send_wait(&resolver, vmac(2));
    drop((gave_up, gave_up_lookup));
    assert_eq!(resolver.waiting(), 3, "nothing asked yet");

    let mut again = send_wait(&resolver, vmac(1));
    assert_eq!(resolver.waiting(), 3, "one forgotten, one added");
    let mut lookup_again = lookup_wait(&resolver, addr(9));
    assert_eq!(resolver.waiting(), 3);

    resolver.clear();
    assert_eq!(resolver.waiting(), 0);
    assert_eq!(again.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(other.try_recv(), Err(TryRecvError::Closed));
    assert_eq!(lookup_again.try_recv(), Err(TryRecvError::Closed));
}

/// The state is given Tokio's time, so paused time moves it, and its next
/// deadline maps back to the Tokio instant one interval after the send:
/// the driver's timer fires exactly when the state's schedule says.
#[tokio::test(start_paused = true)]
async fn the_state_runs_on_tokio_time_and_its_deadline_maps_back_exactly() {
    let resolver = Resolver::with_own(OWN);
    let made_at = tokio::time::Instant::now();
    let t0 = resolver.with_state(|_, now| now);
    tokio::time::advance(Duration::from_millis(250)).await;
    let sent_at = tokio::time::Instant::now();
    let now = resolver.with_state(|_, now| now);
    assert_eq!(now - t0, bacnet_time::Duration::from_millis(250));

    let _rx = send_wait(&resolver, vmac(1));
    let due = resolver.poll();
    assert_eq!(due.resolutions, [vmac(1)]);
    assert_eq!(due.next, Some(now + RESOLUTION_INTERVAL));
    assert_eq!(
        resolver.deadline(due.next),
        Some(sent_at + Duration::from(RESOLUTION_INTERVAL))
    );
    assert_eq!(resolver.deadline(None), None);

    // And times before the resolver was made are on the timeline too, which
    // the tests that backdate the table need.
    let before = t0 - bacnet_time::Duration::from_secs(300);
    assert_eq!(t0 - before, bacnet_time::Duration::from_secs(300));
    // And such an instant maps back to the Tokio instant that long before.
    assert_eq!(
        resolver.deadline(Some(before)),
        made_at.checked_sub(Duration::from_secs(300))
    );
}
