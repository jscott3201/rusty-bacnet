//! What binds a peer's VMAC to its address, and what it takes to move that
//! binding (#2837), with the table's bounds against a flood (#2971): the
//! table and its checks as plain state stepped through explicit instants,
//! then the receive path and the driver under paused time.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, SocketAddrV6};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::Instant;

use super::frame::encoded;
use super::receive::{Receiver, Reply};
use super::receive_counters::ReceiveDrops;
use super::resolve::{
    MAX_CHALLENGES, MAX_RESOLVING, Neighbours, RESOLUTION_ATTEMPTS, RESOLUTION_TIMEOUT, Route,
};
use super::resolve_counters::{Bip6ResolutionCounters, ResolutionCounts};
use super::resolver::{DatagramSender, Driver, Resolver};
use super::socket::{Bip6Socket, PortUse, Role};
use super::vmac_table::{
    BINDING_WINDOW, CHALLENGE_HOLDOFF, Heard, Learn, MAX_PER_PREFIX, MAX_VMAC_TABLE_ENTRIES,
};
use super::*;
use crate::port::ReceivedNpdu;
use crate::udp_metadata::ReceivedDatagram;

pub(super) const OWN: Bip6Vmac = Bip6Vmac::new([0x00, 0x00, 0x0A]);
pub(super) const PEER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD2]);
pub(super) const OTHER: Bip6Vmac = Bip6Vmac::new([0x00, 0x04, 0xD3]);
pub(super) const NPDU: &[u8] = &[0x01, 0x00, 0x10, 0x08];
pub(super) const WAIT: UnresolvedSend = UnresolvedSend::Wait;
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
    let link = super::link::OnLink::new([(local_ip(), 64)]);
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
    let t0 = Instant::now();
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
    let t0 = Instant::now();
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
        let t0 = Instant::now();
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
    let t0 = Instant::now();
    let mut state = bound(t0, &counts);
    let quiet = t0 + BINDING_WINDOW;
    let carried = state.learn(PEER, claimant(), Heard::Carried, quiet, &counts);
    assert_eq!(carried.outcome, Learn::Conflict(on_file()));
    let taken = state.learn(OTHER, on_file(), Heard::Carried, quiet, &counts);
    assert_eq!(taken.outcome, Learn::Taken);
    assert_eq!(state.table.lookup(PEER), Some(on_file()));
    assert_eq!(state.table.lookup(OTHER), None);
    assert_eq!(counts.snapshot().carried_addresses_refused, 1);

    for at in [quiet, t0 + BINDING_WINDOW * 100] {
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
    let t0 = Instant::now();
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
    let t0 = Instant::now();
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

// The receive path and the driver.

/// A socket that records what it sends, and when.
#[derive(Default)]
struct Capture {
    sent: Mutex<Vec<(Instant, Vec<u8>, SocketAddrV6)>>,
}

impl DatagramSender for Capture {
    fn send_to(
        &self,
        bytes: &[u8],
        peer: SocketAddrV6,
    ) -> impl Future<Output = io::Result<usize>> + Send {
        let entry = (Instant::now(), bytes.to_vec(), peer);
        self.sent.lock().unwrap().push(entry);
        std::future::ready(Ok(bytes.len()))
    }
}

impl Capture {
    /// The datagrams of BVLC function `function` sent from `start` on, with
    /// each one's time since then.
    fn sent(&self, function: Bvlc6Function, start: Instant) -> Vec<Sent> {
        let sent = self.sent.lock().unwrap();
        sent.iter()
            .filter(|(at, bytes, _)| *at >= start && bytes[1] == function.to_raw())
            .map(|(at, bytes, to)| (*at - start, bytes.clone(), *to))
            .collect()
    }

    /// The checks' queries sent from `start` on.
    fn queries(&self, start: Instant) -> Vec<Sent> {
        self.sent(Bvlc6Function::VIRTUAL_ADDRESS_RESOLUTION, start)
    }
}

/// One datagram sent: how long after the start, its octets, and where to.
type Sent = (Duration, Vec<u8>, SocketAddrV6);

/// A normal node at `2001:db8::10` with VMAC [`OWN`]: its receive path, the
/// NPDUs it hands up, and its driver sending through a capture.
struct Node {
    receiver: Receiver,
    handed_up: mpsc::Receiver<ReceivedNpdu>,
    resolver: Arc<Resolver>,
    drops: Arc<ReceiveDrops>,
    capture: Arc<Capture>,
}

impl Node {
    async fn start() -> Self {
        // Never used: the tests read what `handle_datagram` returns.
        let socket = Bip6Socket::bind(Ipv6Addr::LOCALHOST, 0, PortUse::Claimed, Role::Normal)
            .await
            .unwrap();
        let (tx, handed_up) = mpsc::channel(16);
        let resolver = Resolver::with_own(OWN);
        let drops = Arc::<ReceiveDrops>::default();
        let capture = Arc::new(Capture::default());
        let driver = Driver {
            socket: Arc::clone(&capture),
            resolver: Arc::clone(&resolver),
            source: OWN,
            resolution_to: SocketAddrV6::new(BACNET_IPV6_MULTICAST_SITE_LOCAL, PORT, 0, 0),
            foreign: None,
        };
        tokio::spawn(driver.run());
        let receiver = Receiver {
            socket: Arc::new(socket),
            tx,
            local_port: PORT,
            vmac: OWN,
            local_ip: local_ip(),
            unicast_ips: vec![local_ip()],
            wildcard_bind: false,
            foreign_bbmd: None,
            neighbours: Arc::clone(&resolver),
            forwarded_group_origin_drops: Arc::default(),
            drops: Arc::clone(&drops),
            nak_quota: Default::default(),
            far_ack_quota: Default::default(),
        };
        Self {
            receiver,
            handed_up,
            resolver,
            drops,
            capture,
        }
    }

    /// Feed in `message` from `peer`, sent to `destination`.
    async fn receive(
        &self,
        message: Bvll6<'_>,
        peer: SocketAddrV6,
        destination: Ipv6Addr,
    ) -> Option<Reply> {
        let frame = encoded(&message).unwrap();
        let received = ReceivedDatagram {
            len: frame.len(),
            peer: SocketAddr::V6(peer),
            destination: IpAddr::V6(destination),
            arrival_index: Some(1),
            os_group_delivery: None,
            arrival_stamp: None,
        };
        self.receiver.handle_datagram(&frame, &received).await
    }

    /// An Original-Unicast-NPDU from [`PEER`]'s VMAC, sent from `peer`.
    async fn unicast_from(&self, peer: SocketAddrV6) {
        let message = Bvll6::OriginalUnicastNpdu {
            source: PEER,
            destination: OWN,
            npdu: NPDU,
        };
        assert_eq!(self.receive(message, peer, local_ip()).await, None);
    }

    /// The source MACs of the NPDUs handed up since the last call.
    fn handed_up(&mut self) -> usize {
        std::iter::from_fn(|| self.handed_up.try_recv().ok()).count()
    }

    /// Send an NPDU to [`PEER`] and say where it went.
    async fn send_to_peer(&self) -> SocketAddrV6 {
        let now = Instant::now();
        let unicasts = || self.capture.sent(Bvlc6Function::ORIGINAL_UNICAST_NPDU, now);
        let before = unicasts().len();
        self.resolver
            .send_unicast(&*self.capture, OWN, WAIT, NPDU, &PEER.octets())
            .await
            .unwrap();
        let sent = unicasts();
        assert_eq!(sent.len(), before + 1, "one datagram: {sent:?}");
        sent[before].2
    }

    fn conflicts(&self) -> u64 {
        self.drops.snapshot().source_binding_conflict
    }
}

/// The Virtual-Address-Resolution from [`OWN`] that a check sends.
const QUERY: [u8; 7] = [0x82, 0x06, 0x00, 0x07, 0x00, 0x00, 0x0A];

/// The attack of #2837: after the peer was heard at its address, one forged
/// datagram under its VMAC from another address, by unicast or to the
/// group, redirects nothing. The frame is dropped, not handed up as the
/// peer's, and this node's next unicast still goes to the real address.
#[tokio::test(start_paused = true)]
async fn a_forged_datagram_does_not_redirect_an_outbound_unicast() {
    let mut node = Node::start().await;
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1);

    node.unicast_from(claimant()).await;
    let broadcast = Bvll6::OriginalBroadcastNpdu {
        source: PEER,
        npdu: NPDU,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    assert_eq!(node.receive(broadcast, claimant(), group).await, None);
    let ack = Bvll6::AddressResolutionAck {
        source: PEER,
        destination: OWN,
    };
    assert_eq!(node.receive(ack, claimant(), local_ip()).await, None);
    assert_eq!(node.handed_up(), 0, "no forged frame passes as the peer's");
    assert_eq!(node.conflicts(), 3);
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    assert_eq!(node.send_to_peer().await, on_file());
    // The peer's own frames still pass.
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1);
}

/// One forged datagram makes this node send at most three small queries,
/// all to the address on file: one when its holder answers, as here, and
/// none for a datagram sent to the group.
#[tokio::test(start_paused = true)]
async fn a_claim_draws_one_query_to_the_address_on_file_which_its_holder_answers() {
    let node = Node::start().await;
    let start = Instant::now();
    node.unicast_from(on_file()).await;
    let broadcast = Bvll6::OriginalBroadcastNpdu {
        source: PEER,
        npdu: NPDU,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    node.receive(broadcast, claimant(), group).await;
    tokio::time::sleep(secs(5)).await;
    assert!(
        node.capture.queries(start).is_empty(),
        "a group datagram starts no check"
    );

    let claimed = Instant::now();
    node.unicast_from(claimant()).await;
    node.unicast_from(claimant()).await;
    tokio::time::sleep(Duration::from_millis(10)).await;
    let query = (Duration::ZERO, QUERY.to_vec(), on_file());
    assert_eq!(node.capture.queries(claimed), std::slice::from_ref(&query));
    let answer = Bvll6::VirtualAddressResolutionAck {
        source: PEER,
        destination: OWN,
    };
    assert_eq!(node.receive(answer, on_file(), local_ip()).await, None);
    tokio::time::sleep(RESOLUTION_TIMEOUT * 2).await;
    assert_eq!(node.capture.queries(claimed), [query], "answered: no retry");
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    let counters = node.resolver.counters();
    assert_eq!(counters.binding_challenge_queries_sent, 1);
    assert_eq!(counters.bindings_moved, 0);
}

/// A peer that moved: its first datagram from the new address is dropped
/// and starts the check, sends go to the old address while it runs, and
/// three seconds on, the old address having stayed silent, the binding has
/// moved and the peer's next datagram is handed up.
#[tokio::test(start_paused = true)]
async fn a_device_that_moved_is_rebound_after_three_unanswered_queries() {
    let mut node = Node::start().await;
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1);
    tokio::time::sleep(secs(30)).await;

    let moved = Instant::now();
    node.unicast_from(claimant()).await;
    assert_eq!(node.handed_up(), 0);
    tokio::time::sleep(secs(1)).await;
    assert_eq!(node.send_to_peer().await, on_file());
    tokio::time::sleep(RESOLUTION_TIMEOUT - secs(1) - Duration::from_millis(1)).await;
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    tokio::time::sleep(Duration::from_millis(2)).await;
    assert_eq!(node.resolver.lookup(PEER), Some(claimant()));
    let queries: Vec<_> = [0, 1, 2]
        .map(|second| (secs(second), QUERY.to_vec(), on_file()))
        .into();
    assert_eq!(node.capture.queries(moved), queries);

    node.unicast_from(claimant()).await;
    assert_eq!(node.handed_up(), 1);
    assert_eq!(node.send_to_peer().await, claimant());
    assert_eq!(node.conflicts(), 1);
    assert_eq!(node.resolver.counters().bindings_moved, 1);
}

/// A Forwarded-NPDU naming a bound peer as its origin at another address
/// never moves the binding, at once or after the peer has gone quiet. The
/// NPDU is still handed up: what a forwarded frame's origin is worth is the
/// network layer's question.
#[tokio::test(start_paused = true)]
async fn a_forwarded_frame_never_rebinds() {
    let mut node = Node::start().await;
    node.unicast_from(on_file()).await;
    let elsewhere = SocketAddrV6::new("2001:db8:0:9::66".parse().unwrap(), PORT, 0, 0);
    let forwarded = || Bvll6::ForwardedNpdu {
        original_source: PEER,
        original_address: elsewhere.into(),
        npdu: NPDU,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    for wait in [Duration::ZERO, BINDING_WINDOW * 2] {
        tokio::time::sleep(wait).await;
        assert_eq!(node.receive(forwarded(), addr(1), group).await, None);
        assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    }
    assert_eq!(node.handed_up(), 3);
    assert_eq!(
        node.conflicts(),
        0,
        "a forwarded frame is not dropped for it"
    );
    assert_eq!(node.resolver.counters().binding_conflicts, 2);
    // The first send after it checks the address on file, and goes there.
    assert_eq!(node.send_to_peer().await, on_file());
}

/// #2971: a Virtual-Address-Resolution is answered at its source and
/// teaches the table nothing, so a host that can route to this node can't
/// fill the table with it. An Address-Resolution for this node from an
/// address that contests a binding is answered too, and moves nothing.
#[tokio::test(start_paused = true)]
async fn a_virtual_address_resolution_is_answered_without_learning_from_it() {
    let node = Node::start().await;
    let request = Bvll6::VirtualAddressResolution { source: OTHER };
    let answer = Reply {
        to: claimant().into(),
        message: Bvll6::VirtualAddressResolutionAck {
            source: OWN,
            destination: OTHER,
        },
    };
    assert_eq!(
        node.receive(request, claimant(), local_ip()).await,
        Some(answer)
    );
    assert_eq!(node.resolver.lookup(OTHER), None);
    assert_eq!(node.resolver.with_state(|state, _| state.table.len()), 0);

    node.unicast_from(on_file()).await;
    let request = Bvll6::AddressResolution {
        source: PEER,
        target: OWN,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    let reply = node.receive(request, claimant(), group).await;
    assert_eq!(reply.map(|reply| reply.to), Some(claimant().into()));
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    assert_eq!(node.conflicts(), 0, "answered, not dropped");
    assert_eq!(node.resolver.counters().binding_conflicts, 1);
}

/// The attack on a binding the table lacks (#2837): a forged forwarded
/// frame gets the peer's VMAC into the table at the attacker's address
/// first. The real peer's first datagram takes the binding at once and is
/// handed up, with no check that the attacker could answer; from then on
/// the attacker's own datagrams are the ones refused.
#[tokio::test(start_paused = true)]
async fn a_carried_binding_gives_way_to_the_real_peer_at_once() {
    let mut node = Node::start().await;
    let start = Instant::now();
    let forged = || Bvll6::ForwardedNpdu {
        original_source: PEER,
        original_address: claimant().into(),
        npdu: NPDU,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    for _ in 0..2 {
        assert_eq!(node.receive(forged(), addr(1), group).await, None);
        tokio::time::sleep(secs(1)).await;
    }
    assert_eq!(node.resolver.lookup(PEER), Some(claimant()));
    assert_eq!(node.handed_up(), 2);

    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1, "the real peer's frame is not dropped");
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    assert_eq!(node.conflicts(), 0);
    assert_eq!(node.send_to_peer().await, on_file());

    // Now the attacker speaks from its address: refused, and the real peer
    // answers the check.
    node.unicast_from(claimant()).await;
    assert_eq!(node.handed_up(), 0);
    tokio::time::sleep(Duration::from_millis(10)).await;
    let answer = Bvll6::VirtualAddressResolutionAck {
        source: PEER,
        destination: OWN,
    };
    assert_eq!(node.receive(answer, on_file(), local_ip()).await, None);
    tokio::time::sleep(RESOLUTION_TIMEOUT * 2).await;
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    let queries = node.capture.queries(start);
    assert_eq!(queries.len(), 1, "{queries:?}");
    assert_eq!(
        queries[0].2,
        on_file(),
        "the attacker is never the one asked"
    );
    let counters = node.resolver.counters();
    assert_eq!(
        (counters.bindings_moved, counters.binding_conflicts),
        (1, 1)
    );
}

/// A device that moved after going quiet for longer than the window: its
/// first unicast from the new address is dropped and starts the check, as
/// inside the window, and three seconds on it is reached at the new
/// address. One that only broadcasts is rebound by its first broadcast.
#[tokio::test(start_paused = true)]
async fn a_quiet_device_that_moved_is_checked_first_unless_it_broadcasts() {
    let mut node = Node::start().await;
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1);
    tokio::time::sleep(BINDING_WINDOW * 3).await;

    let moved = Instant::now();
    node.unicast_from(claimant()).await;
    assert_eq!(node.handed_up(), 0);
    assert_eq!(node.conflicts(), 1);
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    tokio::time::sleep(RESOLUTION_TIMEOUT + Duration::from_millis(1)).await;
    assert_eq!(node.resolver.lookup(PEER), Some(claimant()));
    assert_eq!(node.capture.queries(moved).len(), 3);
    node.unicast_from(claimant()).await;
    assert_eq!(node.handed_up(), 1);

    tokio::time::sleep(BINDING_WINDOW).await;
    let broadcast = Bvll6::OriginalBroadcastNpdu {
        source: PEER,
        npdu: NPDU,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    let asked = Instant::now();
    assert_eq!(node.receive(broadcast, on_file(), group).await, None);
    assert_eq!(node.handed_up(), 1);
    assert_eq!(node.resolver.lookup(PEER), Some(on_file()));
    tokio::time::sleep(secs(5)).await;
    assert!(node.capture.queries(asked).is_empty());
    assert_eq!(node.conflicts(), 1);
    assert_eq!(node.resolver.counters().bindings_moved, 2);
}

/// #2971: a new peer the full table has no room for is not learned, and
/// its frame is handed up all the same: its VMAC is nobody else's, and
/// dropping it would let whoever filled the table silence every newcomer.
#[tokio::test(start_paused = true)]
async fn a_peer_the_full_table_refuses_is_still_heard() {
    let mut node = Node::start().await;
    node.resolver.with_state(|state, _| {
        let now = Instant::now();
        for n in 0..MAX_VMAC_TABLE_ENTRIES {
            let ip = Ipv6Addr::new(0x2001, 0xdb8, 0xbad, n as u16, 0, 0, 0, 1);
            let source = SocketAddrV6::new(ip, PORT, 0, 0);
            assert_eq!(
                state.table.learn(nth(n), source, Heard::Direct, now),
                Learn::Bound
            );
        }
    });
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 1);
    assert_eq!(node.resolver.lookup(PEER), None);
    assert_eq!(node.conflicts(), 0);
    let counters = node.resolver.counters();
    assert_eq!((counters.peers_refused, counters.peers_evicted), (1, 0));
}

/// #2971: a new peer whose own source already holds its share of the table
/// is dropped, not served: each reply to an unlearned peer costs a
/// resolution, and one source must not spend those at will.
#[tokio::test(start_paused = true)]
async fn a_new_peer_over_its_sources_share_is_dropped() {
    let mut node = Node::start().await;
    node.resolver.with_state(|state, _| {
        let now = Instant::now();
        for n in 0..MAX_PER_PREFIX {
            let learned = state
                .table
                .learn(nth(n), addr(0x1000 + n as u16), Heard::Direct, now);
            assert_eq!(learned, Learn::Bound);
        }
    });
    node.unicast_from(on_file()).await;
    assert_eq!(node.handed_up(), 0);
    assert_eq!(node.resolver.lookup(PEER), None);
    assert_eq!(node.drops.snapshot().source_share_full, 1);
    let counters = node.resolver.counters();
    assert_eq!(
        (counters.peers_refused_per_source, counters.peers_refused),
        (1, 0)
    );
    // Its Address-Resolution for this node is still answered, at its
    // source, and what it answers is not dropped.
    let request = Bvll6::AddressResolution {
        source: PEER,
        target: OWN,
    };
    let group = BACNET_IPV6_MULTICAST_SITE_LOCAL;
    let reply = node.receive(request, on_file(), group).await;
    assert_eq!(reply.map(|reply| reply.to), Some(on_file().into()));
    let ack = Bvll6::AddressResolutionAck {
        source: PEER,
        destination: OWN,
    };
    assert_eq!(node.receive(ack, on_file(), local_ip()).await, None);
    assert_eq!(node.drops.snapshot().source_share_full, 1);
    assert_eq!(node.resolver.lookup(PEER), None);
    assert_eq!(node.resolver.counters().peers_refused_per_source, 3);
}

/// A peer that sends from two addresses is visible without debug logging:
/// the drops warn, naming the VMAC and both addresses, at most once per
/// interval with the number dropped since and how many VMACs they were for.
#[tokio::test(start_paused = true)]
async fn binding_conflict_drops_warn_once_per_interval() {
    let drops = ReceiveDrops::default();
    let conflict = |vmac| drops.binding_conflict(vmac, on_file(), claimant());
    assert_eq!(conflict(PEER), Some((1, 1)));
    assert_eq!(conflict(PEER), None);
    assert_eq!(conflict(OTHER), None);
    tokio::time::sleep(crate::warn_throttle::WARNING_INTERVAL).await;
    // Two VMACs since the last warning: the one it names is not the only.
    assert_eq!(conflict(PEER), Some((3, 2)));
    tokio::time::sleep(crate::warn_throttle::WARNING_INTERVAL).await;
    assert_eq!(conflict(PEER), Some((1, 1)));
    // The VMACs are counted up to sixteen, however many there are.
    for n in 0..40 {
        assert_eq!(conflict(nth(n)), None);
    }
    tokio::time::sleep(crate::warn_throttle::WARNING_INTERVAL).await;
    assert_eq!(conflict(nth(0)), Some((41, 16)));
}
