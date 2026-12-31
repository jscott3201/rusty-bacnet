//! A port whose sender ended while the router runs is told apart from a
//! stopped router (#2875): its sends fail as that port's, and the other
//! ports work. When the ports of one broadcast fail for different reasons,
//! a stop is told before a port that is down, and that before a full queue.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bacnet_npdu::{Address, Mac};
use bacnet_router_core::PortId;
use bacnet_test_support::{bounded, spin_until};
use bacnet_transport::port::TransportPort;
use bacnet_transport::test_transport::{StartMode, TestTransport};
use bacnet_types::error::{Error, Lifecycle};

use super::priority_harness::*;
use super::send_queue::CAPACITY;
use super::{
    BACnetRouter, OriginateFailure, Request, RouterOptions, RouterPort, RouterStopFailure,
};

/// A Who-Is, which may go to one station or to all.
const WHO_IS: [u8; 2] = [0x10, 0x08];
/// The same as a stack on the application port writes it: to every network,
/// and to the networks the router is on.
const GLOBAL: [u8; 8] = [1, 0x20, 0xFF, 0xFF, 0, 255, 0x10, 0x08];
const LOCAL: [u8; 4] = [1, 0x00, 0x10, 0x08];

const fn down(network: u16) -> OriginateFailure {
    OriginateFailure::PortDown { network }
}

fn to_port(network: u16) -> Request<'static> {
    Request::new(Address { network, mac: &[5] }, &WHO_IS)
}

fn global() -> Request<'static> {
    let everywhere = Address {
        network: 0xFFFF,
        mac: &[],
    };
    Request::new(everywhere, &WHO_IS)
}

/// Fill `peer`'s queue, one send in progress: it takes no more until the
/// returned send ends.
async fn fill(router: &BACnetRouter, peer: &mut Peer, network: u16) -> Sending {
    router.originate(&to_port(network)).unwrap();
    let in_progress = sending(peer).await;
    for _ in 0..CAPACITY {
        router.originate(&to_port(network)).unwrap();
    }
    assert_eq!(
        router.originate(&to_port(network)),
        Err(OriginateFailure::QueueFull)
    );
    in_progress
}

/// Begin a stop and poll it no further than its signal: every queue is
/// still as it was, and the senders haven't run since.
fn signal_stop(router: &BACnetRouter) {
    let workers = router.lifecycle.workers.as_ref().expect("a running router");
    workers.stop_senders.send_replace(true);
}

/// The sends to a dead port, direct and by a route through it, fail naming
/// its network, each counted as refused; the other port takes its own.
#[tokio::test]
async fn a_dead_port_is_named_and_the_others_work() {
    let (mut router, _apdus, mut peers) = start(2).await;
    let now = router.now();
    assert!(
        router
            .table()
            .add_learned(3000, PortId(0), Mac::from_array([7]), now)
    );
    peers[0].kill(&router, 1000).await;
    let before = router.counters();

    // Again and again: the port doesn't come back.
    for _ in 0..3 {
        assert_eq!(router.originate(&to_port(1000)), Err(down(1000)));
    }
    assert_eq!(router.originate(&to_port(3000)), Err(down(1000)));
    let after = router.counters();
    assert_eq!(after.refused - before.refused, 4);
    assert_eq!(after.originated - before.originated, 4);

    assert_eq!(router.originate(&to_port(2000)), Ok(()));
    let sent = sending(&mut peers[1]).await;
    assert_eq!(sent.to, Some(vec![5]));
    sent.complete.send(Ok(())).unwrap();

    // The stop reports the panic, and from then on the router is stopped.
    let error = router.stop().await.unwrap_err();
    assert!(
        matches!(
            error.failures(),
            [RouterStopFailure::Worker {
                network_number: Some(1000),
                worker: "sender",
                ..
            }]
        ),
        "{error}"
    );
    for network in [1000, 2000] {
        assert_eq!(
            router.originate(&to_port(network)),
            Err(OriginateFailure::Stopped)
        );
    }
}

/// Through the application port a dead port is a transport failure that
/// names it, not this side's closed state, so a client's source audit counts
/// the send as attempted. A broadcast's other copies still go.
#[tokio::test]
async fn the_application_port_fails_the_send_as_the_links() {
    let (mut router, apdus, mut peers) = start(3).await;
    let port = router.application_port(apdus);
    peers[1].kill(&router, 2000).await;
    let to_2000 = [1, 0x20, 0x07, 0xD0, 1, 5, 255, 0x10, 0x08];
    for (what, sent, copies) in [
        ("routed", port.send_unicast(&to_2000, &[1]).await, false),
        ("global", port.send_broadcast(&GLOBAL).await, true),
        ("local", port.send_broadcast(&LOCAL).await, true),
    ] {
        let error = sent.expect_err(what);
        assert_eq!(
            OriginateFailure::from_error(&error),
            Some(down(2000)),
            "{what}: {error:?}"
        );
        assert!(
            matches!(&error, Error::Transport(io) if io.kind() == io::ErrorKind::NetworkDown),
            "{what}: {error:?}"
        );
        assert!(error.to_string().contains("network 2000 is down"));
        for index in [0, 2] {
            if copies {
                let sent = sending(&mut peers[index]).await;
                assert_eq!(sent.to, None, "{what}");
                sent.complete.send(Ok(())).unwrap();
            }
        }
    }
    // The stack on the port isn't told that its link closed.
    assert!(!port.closed_on_purpose());
    router.stop().await.unwrap_err();
}

/// How both broadcasts fail, the global one and the local one that goes to
/// each attached network.
async fn both_fail(router: &BACnetRouter, port: &impl TransportPort, expected: OriginateFailure) {
    assert_eq!(router.originate(&global()), Err(expected), "global");
    let error = port.send_broadcast(&LOCAL).await.unwrap_err();
    if expected == OriginateFailure::Stopped {
        assert!(
            matches!(error, Error::State(Lifecycle::Closed, _)),
            "local: {error:?}"
        );
    } else {
        assert_eq!(
            OriginateFailure::from_error(&error),
            Some(expected),
            "local: {error:?}"
        );
    }
}

/// A live port with a full queue beside a dead one: the dead one is told,
/// whichever comes first.
#[tokio::test]
async fn a_dead_port_is_told_before_a_full_queue() {
    for (full, dead) in [(0, 1), (1, 0)] {
        let (mut router, apdus, mut peers) = start(2).await;
        let port = router.application_port(apdus);
        let network = |index: usize| (index as u16 + 1) * 1000;
        let _in_progress = fill(&router, &mut peers[full], network(full)).await;
        both_fail(&router, &port, OriginateFailure::QueueFull).await;
        // The broadcasts just queued on it go first.
        for _ in 0..2 {
            let sent = sending(&mut peers[dead]).await;
            sent.complete.send(Ok(())).unwrap();
        }
        peers[dead].kill(&router, network(dead)).await;
        both_fail(&router, &port, down(network(dead))).await;
        router.stop().await.unwrap_err();
    }
}

/// Two dead ports: the first in port order is told, whichever died first.
#[tokio::test]
async fn the_first_of_two_dead_ports_is_told() {
    for order in [[1, 2], [2, 1]] {
        let (mut router, apdus, mut peers) = start(3).await;
        let port = router.application_port(apdus);
        for index in order {
            let network = (index as u16 + 1) * 1000;
            peers[index].kill(&router, network).await;
        }
        both_fail(&router, &port, down(2000)).await;
        router.stop().await.unwrap_err();
    }
}

/// A copy the engine refuses, too long for its port, beside a dead port:
/// the dead port is told, whichever comes first.
#[tokio::test]
async fn a_dead_port_is_told_before_a_copy_too_long() {
    for (short, dead) in [(0, 1), (1, 0)] {
        let (mut router, apdus, mut peers) = start(2).await;
        let port = router.application_port(apdus);
        let mut long = LOCAL.to_vec();
        long.resize(600, 0);
        let limits = bacnet_npdu::NpduLimits::both(480);
        router.shared.set_port_limits(PortId(short), limits);
        let error = port.send_broadcast(&long).await.unwrap_err();
        assert!(matches!(error, Error::SendTooLong { .. }), "{error:?}");
        let sent = sending(&mut peers[dead]).await;
        sent.complete.send(Ok(())).unwrap();
        let network = (dead as u16 + 1) * 1000;
        peers[dead].kill(&router, network).await;
        let error = port.send_broadcast(&long).await.unwrap_err();
        assert_eq!(OriginateFailure::from_error(&error), Some(down(network)));
        router.stop().await.unwrap_err();
    }
}

/// The order for every pair of failures, whichever port comes first. A stop
/// that begins between two ports' copies can leave a dead port beside a
/// stopping one, which no test can hold still.
#[test]
fn a_stop_ranks_before_a_dead_port_before_a_full_queue() {
    use super::OriginateError;
    use super::originate::worse;
    use OriginateFailure::{QueueFull, Refused, Stopped};
    let refused = Refused(OriginateError::Busy);
    for (high, low) in [
        (Stopped, down(1)),
        (Stopped, QueueFull),
        (Stopped, refused),
        (down(1), QueueFull),
        (down(1), refused),
    ] {
        assert_eq!(worse(high, low), high, "{high:?} first, {low:?}");
        assert_eq!(worse(low, high), high, "{low:?} first, {high:?}");
    }
    // Of a rank, the first in port order.
    for (first, later) in [
        (down(1), down(2)),
        (QueueFull, refused),
        (refused, QueueFull),
    ] {
        assert_eq!(worse(first, later), first);
    }
}

/// Once a stop has begun, a port that was already dead reads as the
/// stopping router, beside a full queue too, though no queue has closed
/// for the stop yet.
#[tokio::test]
async fn a_stop_is_told_before_a_dead_port_and_a_full_queue() {
    let (mut router, apdus, mut peers) = start(2).await;
    let port = router.application_port(apdus);
    let _in_progress = fill(&router, &mut peers[0], 1000).await;
    peers[1].kill(&router, 2000).await;
    both_fail(&router, &port, down(2000)).await;
    signal_stop(&router);
    // No await that yields since: port 0's queue is still full and open.
    assert_eq!(
        router.originate(&to_port(1000)),
        Err(OriginateFailure::QueueFull)
    );
    assert_eq!(
        router.originate(&to_port(2000)),
        Err(OriginateFailure::Stopped)
    );
    both_fail(&router, &port, OriginateFailure::Stopped).await;
    router.stop().await.unwrap_err();
}

/// A router with no port left fails every send as stopped, though no one
/// stopped it. The links' receive queues close as they stop, as real links'
/// do: a dead port's dispatch then ends, and with the last one the queues
/// go. While another port is left, the dead one is still named.
#[tokio::test]
async fn with_no_port_left_every_send_fails_as_stopped() {
    for count in [1, 2] {
        // The ports up to this one panic in their next send.
        let dead = Arc::new(AtomicU8::new(0));
        let ports = (1..=count).map(|mac| {
            let dead = dead.clone();
            let link = TestTransport::builder()
                .local_mac(&[mac])
                .start(StartMode::Fresh(16))
                .on_send(move |_| {
                    assert!(dead.load(Ordering::SeqCst) < mac, "the test's link panics");
                    async { Ok(()) }
                })
                .build();
            RouterPort::new(link, u16::from(mac) * 1000)
        });
        let started = BACnetRouter::start(ports.collect(), RouterOptions::new())
            .await
            .unwrap();
        let mut router = started.router;
        let port = router.application_port(started.apdus);
        for mac in 1..=count {
            let network = u16::from(mac) * 1000;
            dead.store(mac, Ordering::SeqCst);
            assert_eq!(router.originate(&to_port(network)), Ok(()));
            let workers = router.lifecycle.workers.as_ref().unwrap();
            let dispatch = &workers.dispatch[usize::from(mac) - 1];
            spin_until("the dead port's dispatch to end", async || {
                dispatch.is_finished()
            })
            .await;
            let expected = if mac < count {
                down(network)
            } else {
                OriginateFailure::Stopped
            };
            assert_eq!(router.originate(&to_port(network)), Err(expected));
            both_fail(&router, &port, expected).await;
        }
        assert!(!port.closed_on_purpose());
        router.stop().await.unwrap_err();
    }
}

/// Send from another thread until a send fails other than for a full queue.
/// Returns once one was taken, with the thread's task, which gives that
/// failure.
///
/// The two tests below race this thread against a stop in real time. A
/// paused clock can't stand in: there is no timer to move, and it would run
/// the send and the stop in turn, never one inside the other.
async fn send_until_refused(router: &BACnetRouter) -> tokio::task::JoinHandle<OriginateFailure> {
    let (outputs, shared) = (router.outputs.clone(), router.shared.clone());
    let (sent, begun) = tokio::sync::oneshot::channel();
    let sender = tokio::task::spawn_blocking(move || {
        let mut sent = Some(sent);
        loop {
            match super::originate::originate(&outputs, &shared, &global()) {
                Ok(()) | Err(OriginateFailure::QueueFull) => {}
                Err(failure) => return failure,
            }
            if let Some(sent) = sent.take() {
                let _ = sent.send(());
            }
        }
    });
    bounded(begun).await.unwrap();
    sender
}

/// Sends from another thread all through a stop: each is taken, or refused
/// for a full queue until the stop closes it, and then as stopped. None
/// ever reads as a dead port, since the stop signals before a queue closes.
#[tokio::test]
async fn no_send_during_a_stop_reads_as_a_dead_port() {
    for round in 0..200 {
        let (mut router, _apdus, _peers) = start(2).await;
        let sender = send_until_refused(&router).await;
        router.stop().await.unwrap();
        let failure = bounded(sender).await.unwrap();
        assert_eq!(failure, OriginateFailure::Stopped, "round {round}");
    }
}

/// The same through a drop on a thread with no runtime, which can't run the
/// stop: the workers' own drop signals the senders.
#[tokio::test]
async fn no_send_during_a_drop_reads_as_a_dead_port() {
    for round in 0..50 {
        let (router, _apdus, _peers) = start(2).await;
        let sender = send_until_refused(&router).await;
        std::thread::spawn(move || drop(router)).join().unwrap();
        let failure = bounded(sender).await.unwrap();
        assert_eq!(failure, OriginateFailure::Stopped, "round {round}");
    }
}
