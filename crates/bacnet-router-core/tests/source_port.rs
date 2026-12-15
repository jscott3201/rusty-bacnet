//! A frame whose SNET names a network the table places behind another
//! port than the one it came in on (#2837): dropped and counted before the
//! router routes it, relays it, delivers it or reads it as a network
//! message, with no reject.
//!
//! The standard fixture: port 0 on network 1, port 1 on network 2, and
//! network 9 learned behind R7 on port 1. Network 2 is the case of a
//! network directly connected on the other port; network 9, of one reached
//! through a router there.

mod fixture;

use bacnet_router_core::npdu::{NetworkMessageType, Npdu, RejectMessageReason};
use bacnet_router_core::router::{Counters, Discard, Kind};
use bacnet_router_core::table::Reachability;
use bacnet_router_core::{Instant, PortId};
use fixture::{
    CONFIRMED, NODE_A, OWN_0, Outcome, R7, Recorder, TestRouter, UNCONFIRMED, addr, at, bytes,
    deliver, deliver_broadcast, learn_9_via_r7, networks, reject_data, router, router_counts,
};

/// A client on network 1, beside node A, that a forged answer would reach.
const CLIENT: &[u8] = &[10, 0, 0, 20, 0xBA, 0xC0];
/// The device a forged frame claims to be from, as its SADR.
const DEVICE: &[u8] = &[0x05];

/// The standard router, with network 9 learned behind R7.
fn routed() -> TestRouter {
    let mut router = router();
    learn_9_via_r7(&mut router, Instant::ZERO);
    router
}

/// `npdu` with `snet` and [`DEVICE`] as its SNET and SADR.
fn from(snet: u16, mut npdu: Npdu<'_>) -> Vec<u8> {
    npdu.source = Some(addr(snet, DEVICE));
    bytes(&npdu)
}

/// An APDU for DNET `dnet` and DADR `dadr`, or for no DNET.
fn apdu<'a>(destination: Option<(u16, &'a [u8])>, apdu: &'static [u8]) -> Npdu<'a> {
    Npdu {
        destination: destination.map(|(network, mac)| addr(network, mac)),
        ..Npdu::apdu(apdu)
    }
}

/// A network message of `kind` with `data`.
fn control<'a>(kind: NetworkMessageType, data: &'a [u8]) -> Npdu<'a> {
    Npdu::message(kind, data)
}

/// The counts of a router that dropped `n` frames for their SNET and did
/// nothing else.
fn dropped(n: u32) -> Counters {
    router_counts(|counts| counts.source_behind_other_port_drops = n)
}

/// Every kind of frame that takes its SNET as evidence: routed on, relayed
/// back onto the arrival network (the forged answer of #2837), for the
/// router's own application, a global broadcast, and the network messages
/// that change the table or are passed on.
fn frames(snet: u16) -> Vec<(&'static str, Vec<u8>)> {
    let i_am = networks(&[60]);
    let reject = reject_data(RejectMessageReason::NOT_DIRECTLY_CONNECTED, 9);
    let busy = networks(&[9]);
    let search = 61u16.to_be_bytes();
    let mut reject_to_a = control(NetworkMessageType::REJECT_MESSAGE_TO_NETWORK, &reject);
    reject_to_a.destination = Some(addr(1, NODE_A));
    vec![
        ("routed on", from(snet, apdu(Some((9, &[7])), CONFIRMED))),
        (
            "relayed back",
            from(snet, apdu(Some((1, CLIENT)), CONFIRMED)),
        ),
        ("local, no DNET", from(snet, apdu(None, CONFIRMED))),
        (
            "local, own DADR",
            from(snet, apdu(Some((1, OWN_0)), CONFIRMED)),
        ),
        ("global", from(snet, apdu(Some((0xFFFF, &[])), UNCONFIRMED))),
        (
            "I-Am-Router",
            from(
                snet,
                control(NetworkMessageType::I_AM_ROUTER_TO_NETWORK, &i_am),
            ),
        ),
        (
            "Reject, for the router",
            from(
                snet,
                control(NetworkMessageType::REJECT_MESSAGE_TO_NETWORK, &reject),
            ),
        ),
        ("Reject, passed on", from(snet, reject_to_a)),
        (
            "Router-Busy",
            from(
                snet,
                control(NetworkMessageType::ROUTER_BUSY_TO_NETWORK, &busy),
            ),
        ),
        (
            "Who-Is-Router",
            from(
                snet,
                control(NetworkMessageType::WHO_IS_ROUTER_TO_NETWORK, &search),
            ),
        ),
        (
            "Initialize-Routing-Table query",
            from(
                snet,
                control(NetworkMessageType::INITIALIZE_ROUTING_TABLE, &[0]),
            ),
        ),
    ]
}

/// From node A on port 0, a frame of any kind that names network 2 (on
/// port 1) or network 9 (behind R7 on port 1) as its SNET is dropped and
/// counted: nothing is sent, no reject among it, the host is asked nothing
/// and the table is unchanged.
#[test]
fn an_snet_behind_the_other_port_is_dropped_whatever_the_frame() {
    for snet in [2, 9] {
        for (name, frame) in frames(snet) {
            let mut router = routed();
            let mut host = Recorder::default();
            let (outcome, sent) = deliver(&mut router, &mut host, 0, NODE_A, &frame, at(1));
            let case = format!("SNET {snet}, {name}");
            assert_eq!(
                outcome,
                Outcome::Discarded(Discard::SourceBehindOtherPort {
                    snet,
                    behind: PortId(1)
                }),
                "{case}"
            );
            assert!(sent.is_empty(), "{case}: {sent:?}");
            assert!(host.asked.is_empty(), "{case}: {:?}", host.asked);
            assert!(host.events.is_empty(), "{case}: {:?}", host.events);
            assert_eq!(router.counters(), dropped(1), "{case}");
            assert_eq!(router.table().lookup(60), None, "{case}: nothing learned");
            assert_eq!(
                router.table().effective_reachability(9, at(1)),
                Some(Reachability::Reachable),
                "{case}: no mark"
            );
        }
    }
}

/// The same frames as a link broadcast, the way an I-Am-Router or a
/// Who-Is-Router comes, are dropped the same way.
#[test]
fn a_broadcast_one_is_dropped_too() {
    for (name, frame) in frames(9) {
        let mut router = routed();
        let mut host = Recorder::default();
        let (outcome, sent) = deliver_broadcast(&mut router, &mut host, 0, NODE_A, &frame, at(1));
        assert_eq!(
            outcome,
            Outcome::Discarded(Discard::SourceBehindOtherPort {
                snet: 9,
                behind: PortId(1)
            }),
            "{name}"
        );
        assert!(sent.is_empty(), "{name}: {sent:?}");
        assert_eq!(router.counters(), dropped(1), "{name}");
    }
}

/// The attack of #2837 in full: a station on network 1 hands the router an
/// answer that claims device 5 on network 9 and is addressed to a client
/// on network 1. Without the check the router sent it back out of port 0
/// from its own address, keeping SNET 9, which the client would take as an
/// answer relayed from the device. Now nothing goes out, however often it
/// is tried, and each try is counted.
#[test]
fn a_forged_answer_is_not_relayed_back_to_its_network() {
    let mut router = routed();
    let answer = from(9, apdu(Some((1, CLIENT)), &[0x20, 0x01, 0x0C]));
    for tries in 1..=3 {
        let (outcome, sent) = deliver(
            &mut router,
            &mut Recorder::default(),
            0,
            NODE_A,
            &answer,
            at(1),
        );
        assert_eq!(
            outcome,
            Outcome::Discarded(Discard::SourceBehindOtherPort {
                snet: 9,
                behind: PortId(1)
            })
        );
        assert!(sent.is_empty(), "{sent:?}");
        assert_eq!(router.counters(), dropped(tries));
    }
}

/// The same frames through the port the SNET is behind pass the check:
/// each does what it did before #2837. Router R7 relays them on port 1,
/// network 2's own port and network 9's route.
#[test]
fn the_same_snet_through_its_own_port_passes() {
    for snet in [2, 9] {
        for (name, frame) in frames(snet) {
            let mut router = routed();
            let (outcome, _) = deliver(&mut router, &mut Recorder::default(), 1, R7, &frame, at(1));
            let case = format!("SNET {snet}, {name}");
            assert!(
                !matches!(
                    outcome,
                    Outcome::Discarded(Discard::SourceBehindOtherPort { .. })
                ),
                "{case}: {outcome:?}"
            );
            assert_eq!(
                router.counters().source_behind_other_port_drops,
                0,
                "{case}"
            );
        }
    }
}

/// An SNET the table doesn't hold passes, from any port: the router can't
/// tell where that network is. So does the arrival network's own number.
/// This is the check's stated residual.
#[test]
fn an_snet_the_table_lacks_passes() {
    let mut router = routed();
    for (snet, port, link) in [(70, 0, NODE_A), (70, 1, R7), (1, 0, NODE_A)] {
        let frame = from(snet, apdu(Some((1, CLIENT)), CONFIRMED));
        let (outcome, sent) = deliver(
            &mut router,
            &mut Recorder::default(),
            port,
            link,
            &frame,
            at(1),
        );
        assert_eq!(outcome, Outcome::Handled, "SNET {snet} on port {port}");
        // Relayed to the client, keeping its SNET and SADR.
        assert_eq!(sent.len(), 1, "SNET {snet} on port {port}");
        assert_eq!((sent[0].port, sent[0].to.as_deref()), (0, Some(CLIENT)));
        assert_eq!(sent[0].kind, Kind::Forward);
        assert_eq!(sent[0].parsed().source, Some(addr(snet, DEVICE)));
    }
    assert_eq!(router.counters().source_behind_other_port_drops, 0);
}

/// The check reads the table as it is when the frame comes: once network
/// 70 is learned behind R7, an SNET of 70 from port 0 is dropped, and a
/// route that moves to port 0 lets it through again.
#[test]
fn the_check_follows_the_table() {
    let mut router = routed();
    let frame = from(70, apdu(Some((1, CLIENT)), CONFIRMED));
    let r7 = bacnet_router_core::npdu::Mac::from_slice(R7).unwrap();
    assert!(router.table_mut().add_learned(70, PortId(1), r7, at(0)));
    let (outcome, _) = deliver(
        &mut router,
        &mut Recorder::default(),
        0,
        NODE_A,
        &frame,
        at(1),
    );
    assert_eq!(
        outcome,
        Outcome::Discarded(Discard::SourceBehindOtherPort {
            snet: 70,
            behind: PortId(1)
        })
    );
    let relay = bacnet_router_core::npdu::Mac::from_slice(NODE_A).unwrap();
    assert!(
        router
            .table_mut()
            .learn(70, PortId(0), relay, at(2))
            .applied()
    );
    assert_eq!(router.table().lookup(70).unwrap().port(), PortId(0));
    let (outcome, sent) = deliver(
        &mut router,
        &mut Recorder::default(),
        0,
        NODE_A,
        &frame,
        at(3),
    );
    assert_eq!(outcome, Outcome::Handled);
    assert_eq!(sent.len(), 1);
    assert_eq!(router.counters().source_behind_other_port_drops, 1);
}

/// A frame naming the router's own address on network 2 as its source,
/// through port 0, is the router's own come back (or forged as it), and is
/// counted as that, the narrower reason (#2021), whatever the frame.
#[test]
fn the_routers_own_address_counts_as_its_own() {
    let own = |npdu: Npdu<'_>| {
        bytes(&Npdu {
            source: Some(addr(2, fixture::OWN_1)),
            ..npdu
        })
    };
    for frame in [
        own(apdu(Some((1, CLIENT)), CONFIRMED)),
        own(apdu(Some((0xFFFF, &[])), UNCONFIRMED)),
    ] {
        let mut router = routed();
        let (outcome, sent) = deliver(
            &mut router,
            &mut Recorder::default(),
            0,
            NODE_A,
            &frame,
            at(1),
        );
        assert_eq!(outcome, Outcome::Discarded(Discard::OwnSource));
        assert!(sent.is_empty());
        assert_eq!(
            router.counters(),
            router_counts(|counts| counts.own_source_drops = 1)
        );
    }
}

/// A frame refused at admission for an over-long DADR draws reject reason 6
/// toward its SNET and SADR, except when that SNET lies behind another
/// port: the source it names is in doubt, so nothing is sent (#2837). It
/// counts as an address length drop, as before.
#[test]
fn an_over_long_address_draws_no_reject_toward_an_snet_behind_another_port() {
    let over_long = |snet: u16| {
        let mut out = vec![1, 0x28, 0, 9, 19];
        out.extend_from_slice(&[0xAA; 19]);
        out.extend_from_slice(&snet.to_be_bytes());
        out.extend_from_slice(&[1, 0x05, 255]);
        out.extend_from_slice(CONFIRMED);
        out
    };
    for (snet, rejected) in [(2, false), (9, false), (1, true), (70, true)] {
        let mut router = routed();
        let (outcome, sent) = deliver(
            &mut router,
            &mut Recorder::default(),
            0,
            NODE_A,
            &over_long(snet),
            at(1),
        );
        assert!(
            matches!(outcome, Outcome::Discarded(Discard::AddressTooLong { .. })),
            "SNET {snet}: {outcome:?}"
        );
        assert_eq!(sent.len(), usize::from(rejected), "SNET {snet}: {sent:?}");
        assert_eq!(router.counters().address_length_drops, 1, "SNET {snet}");
        assert_eq!(router.counters().source_behind_other_port_drops, 0);
    }
}
