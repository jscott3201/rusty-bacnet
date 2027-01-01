//! When a stop makes the link read as closed on purpose (#3160): from the
//! Disconnect-Request on, since the receive task then ends at the hub's
//! answer, or at the hub's close, without a reconnect, so its queue can
//! close while the stop still waits, or after it is cancelled. A stop
//! cancelled before its goodbye goes out leaves the link running; one
//! after the hub link ended on its own marks it at once. A stop cancelled
//! during a reconnect is forgotten once the reconnect succeeds, and so is
//! one cancelled after a reconnect that succeeded while it ran, but a
//! reconnect that lands between a stop's last mark and its abort leaves the
//! mark (#3173). Tokio's paused clock and sockets that record each close.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_types::error::Error;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;

use super::disconnect_wait_tests::{disconnect_request, send_ack};
use super::hold;
use crate::port::{ReceivedNpdu, TransportPort};
use crate::sc::close_test_support::{Probe, Recorder, recorder};
use crate::sc::data_attribute_tests::hub_accept;
use crate::sc::{ScConnectionState, ScReconnectConfig, ScTransport, WebSocketPort};
use crate::sc_frame::{ScFunction, ScMessage, encode_sc_message};

/// A connected transport over a recording socket, with its receive queue.
async fn connected() -> (ScTransport<Recorder>, Probe, mpsc::Receiver<ReceivedNpdu>) {
    let (socket, probe) = recorder();
    let mut transport = ScTransport::new(socket, [0x01; 6]).with_device_uuid([1; 16]);
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    (transport, probe, started.unwrap())
}

/// An NPDU the hub relays from another node.
async fn relay(hub: &crate::sc::LoopbackWebSocket) {
    let relayed = ScMessage {
        function: ScFunction::EncapsulatedNpdu,
        message_id: 0x77,
        originating_vmac: Some([0x20; 6]),
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from_static(&[0x01, 0x00]),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &relayed);
    hub.send(buf.freeze()).await.unwrap();
}

/// A stop cancelled while it waits for the hub socket, before its goodbye
/// goes out, leaves the link running and not closed on purpose.
#[tokio::test(start_paused = true)]
async fn a_stop_cancelled_before_its_goodbye_leaves_the_link_running() {
    let (transport, probe, mut received) = connected().await;
    let slot = transport.ws_shared.clone().expect("started");
    let held = slot.lock().await;
    {
        let stop = transport.stop();
        tokio::pin!(stop);
        tokio::select! {
            biased;
            _ = &mut stop => panic!("the stop did not wait for the hub socket"),
            () = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
    drop(held);
    assert!(!transport.closed_on_purpose());
    relay(&probe.hub).await;
    let npdu = tokio::time::timeout(Duration::from_secs(1), received.recv())
        .await
        .expect("the link still receives")
        .expect("the queue is open");
    assert_eq!(&npdu.npdu[..], &[0x01, 0x00]);
    assert!(!transport.closed_on_purpose());
}

/// A stop cancelled while it waits for the hub's answer has closed the
/// link: the answer ends the receive task with no further stop.
#[tokio::test(start_paused = true)]
async fn a_stop_cancelled_while_the_hub_answers_has_closed_the_link() {
    let (transport, probe, mut received) = connected().await;
    let request = tokio::select! {
        _ = transport.stop() => panic!("the stop did not wait for the answer"),
        request = disconnect_request(&probe.hub) => request,
    };
    assert!(transport.closed_on_purpose());
    send_ack(&probe.hub, request.message_id).await;
    let end = tokio::time::timeout(Duration::from_secs(1), received.recv()).await;
    assert!(end.expect("the queue closes").is_none());
    assert!(transport.closed_on_purpose());
}

/// A stop the hub answers reads as closed on purpose by the time the
/// receive queue closes, which is at the answer, while the stop still
/// waits for its close.
#[tokio::test(start_paused = true)]
async fn a_stop_reads_as_closed_on_purpose_when_its_queue_closes() {
    let (transport, probe, mut received) = connected().await;
    // The close takes its whole grace, so the queue closes first.
    probe
        .hang_close
        .store(true, std::sync::atomic::Ordering::Release);
    let hub = probe.hub;
    let answer = tokio::spawn(async move {
        let request = disconnect_request(&hub).await;
        send_ack(&hub, request.message_id).await;
        hub
    });
    let (stopped, at_queue_close) = tokio::join!(transport.stop(), async {
        assert!(received.recv().await.is_none());
        transport.closed_on_purpose()
    });
    stopped.unwrap();
    let _hub = answer.await.unwrap();
    assert!(
        at_queue_close,
        "the queue closed before the link read as closed on purpose"
    );
    assert!(transport.closed_on_purpose());
}

/// With direct links on, the queue outlives a hub link that ended on its
/// own, and the direct links' shutdown in a later stop lets go of it,
/// before the goodbye runs (here held back on the connection): the link
/// reads as closed on purpose by then.
#[cfg(feature = "sc-tls")]
#[tokio::test(start_paused = true)]
async fn a_stop_after_the_hub_link_ended_reads_as_closed_on_purpose_when_direct_lets_go() {
    use bacnet_types::sync::MutexExt;
    use tokio::task::JoinHandle;
    let (socket, probe) = recorder();
    let mut transport = ScTransport::new(socket, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_direct_discovery(true);
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    let mut received = started.unwrap();
    // The hub goes: with no reconnect, the receive task ends.
    drop(probe);
    while !transport
        .recv_task
        .locked()
        .as_ref()
        .is_some_and(JoinHandle::is_finished)
    {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(!transport.closed_on_purpose(), "a failed hub link");
    assert!(
        matches!(received.try_recv(), Err(mpsc::error::TryRecvError::Empty)),
        "the direct intake keeps the queue open"
    );
    let conn = transport.connection.clone().expect("started");
    let held = conn.lock().await;
    let (stopped, at_queue_close) = tokio::join!(transport.stop(), async {
        assert!(received.recv().await.is_none());
        let at_queue_close = transport.closed_on_purpose();
        drop(held);
        at_queue_close
    });
    stopped.unwrap();
    assert!(
        at_queue_close,
        "the queue closed before the link read as closed on purpose"
    );
}

/// A malformed answer to the Disconnect-Request of a stop that was then
/// cancelled ends the receive task, as a sound answer does, rather than
/// starting a reconnect.
#[tokio::test(start_paused = true)]
async fn a_malformed_answer_to_a_cancelled_stop_s_goodbye_ends_the_link() {
    let (socket, probe) = recorder();
    let (dialled_tx, mut dialled) = mpsc::unbounded_channel::<Probe>();
    let mut transport = ScTransport::new(socket, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_reconnect(ScReconnectConfig {
            initial_delay_ms: 25,
            max_delay_ms: 25,
            max_retries: Some(1),
        })
        .with_connector(move || {
            let (socket, probe) = recorder();
            let _ = dialled_tx.send(probe);
            async { Ok(socket) }
        });
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    let mut received = started.unwrap();
    tokio::select! {
        _ = transport.stop() => panic!("the stop did not wait for the answer"),
        _ = disconnect_request(&probe.hub) => {}
    }
    assert!(transport.closed_on_purpose());
    // A BVLC-Result too short to decode.
    probe
        .hub
        .send(Bytes::from(vec![ScFunction::Result.to_raw(), 0x00]))
        .await
        .unwrap();
    let end = tokio::time::timeout(Duration::from_secs(1), received.recv()).await;
    assert!(end.expect("the queue closes").is_none());
    assert!(dialled.try_recv().is_err(), "no reconnect");
    assert!(transport.closed_on_purpose());
}

/// A started transport that reconnects, after a wait of `delay_ms` and one
/// round per loss, through a connector that hands the test each socket it
/// dials and fails every dial past the first; its receive queue; and the
/// dials.
async fn reconnecting(
    delay_ms: u64,
) -> (
    ScTransport<Recorder>,
    Probe,
    mpsc::Receiver<ReceivedNpdu>,
    mpsc::UnboundedReceiver<Probe>,
) {
    let (socket, probe) = recorder();
    let (dialled_tx, dialled) = mpsc::unbounded_channel::<Probe>();
    let dials = Arc::new(AtomicUsize::new(0));
    let mut transport = ScTransport::new(socket, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_reconnect(ScReconnectConfig {
            initial_delay_ms: delay_ms,
            max_delay_ms: delay_ms,
            max_retries: Some(1),
        })
        .with_connector(move || {
            let socket = (dials.fetch_add(1, Ordering::SeqCst) == 0).then(|| {
                let (socket, probe) = recorder();
                let _ = dialled_tx.send(probe);
                socket
            });
            async move { socket.ok_or_else(|| Error::Transport(std::io::Error::other("no hub"))) }
        });
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    (transport, probe, started.unwrap(), dialled)
}

/// Whether the transport reads as connected to its hub.
fn connected_to_hub(transport: &ScTransport<Recorder>) -> bool {
    *transport.state_tx.borrow() == ScConnectionState::Connected
}

/// A stop that runs while the hub link reconnects marks the link as it
/// closes the lost socket. Cancelled within the close's grace, it leaves
/// the link running, and once the reconnect succeeds the mark is gone: a
/// real failure after it reads as one, not as closed on purpose.
#[tokio::test(start_paused = true)]
async fn a_stop_cancelled_during_a_reconnect_is_forgotten_once_it_reconnects() {
    let (transport, probe, mut received, mut dialled) = reconnecting(2_000).await;
    // The hub link fails, and the lost socket's close takes its whole grace.
    let Probe {
        hub, hang_close, ..
    } = probe;
    hang_close.store(true, Ordering::Release);
    drop(hub);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!connected_to_hub(&transport), "reconnecting");
    {
        let stop = transport.stop();
        tokio::pin!(stop);
        tokio::select! {
            biased;
            _ = &mut stop => panic!("the stop did not wait for the close"),
            () = tokio::time::sleep(Duration::from_millis(500)) => {}
        }
    }
    assert!(
        transport.closed_on_purpose(),
        "the stop closed the lost socket"
    );

    let back = dialled.recv().await.expect("the reconnect dials");
    hub_accept(&back.hub, [0x10; 6]).await;
    relay(&back.hub).await;
    let npdu = tokio::time::timeout(Duration::from_secs(1), received.recv())
        .await
        .expect("the link receives again")
        .expect("the queue is open");
    assert_eq!(&npdu.npdu[..], &[0x01, 0x00]);
    assert!(
        !transport.closed_on_purpose(),
        "the reconnect forgot the mark"
    );

    // A real failure: the hub goes, and the one dial left fails.
    drop(back);
    let end = tokio::time::timeout(Duration::from_secs(10), received.recv()).await;
    assert!(end.expect("the queue closes").is_none());
    assert!(!transport.closed_on_purpose(), "the end reads as a failure");
}

/// A reconnect that succeeds after a stop's last mark and before the stop
/// aborts the receive task leaves the mark: the stop's queue closes with
/// the link reading as closed on purpose. The stop is held between its
/// last mark and its abort, then on the hub socket's slot, so the queue
/// closes while it still runs.
#[tokio::test(start_paused = true)]
async fn a_reconnect_between_a_stop_s_mark_and_its_abort_leaves_the_mark() {
    let (transport, probe, mut received, mut dialled) = reconnecting(2_000).await;
    drop(probe);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!connected_to_hub(&transport), "reconnecting");
    let slot = transport.ws_shared.clone().expect("started");
    let (reached, release) = hold::arm(&transport.stop_gate);
    let (stopped, at_queue_close) = tokio::join!(transport.stop(), async {
        reached.await.expect("the stop holds before its abort");
        assert!(transport.closed_on_purpose(), "the stop marked the link");
        let back = dialled.recv().await.expect("the reconnect dials");
        hub_accept(&back.hub, [0x10; 6]).await;
        let mut states = transport.state_tx.subscribe();
        let up = states.wait_for(|state| *state == ScConnectionState::Connected);
        up.await.expect("the transport is there");
        // The receive task runs on to its next wait, past the reconnect.
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert!(transport.closed_on_purpose(), "the reconnect kept the mark");
        let held = slot.lock().await;
        drop(release);
        assert!(received.recv().await.is_none());
        let at_queue_close = transport.closed_on_purpose();
        drop(held);
        drop(back);
        at_queue_close
    });
    stopped.unwrap();
    assert!(at_queue_close, "the queue closed with the mark cleared");
    assert!(transport.closed_on_purpose());
}

/// A reconnect that succeeds while a stop runs, before the stop's last
/// mark, clears the mark the stop made as it closed the lost socket.
/// Cancelled then, the stop leaves the link running and not closed on
/// purpose, and a real failure after it reads as one.
#[tokio::test(start_paused = true)]
async fn a_stop_cancelled_after_a_reconnect_during_it_leaves_the_link_running() {
    let (transport, probe, mut received, mut dialled) = reconnecting(200).await;
    // The hub link fails, and the lost socket's close takes its whole grace.
    let Probe {
        hub, hang_close, ..
    } = probe;
    hang_close.store(true, Ordering::Release);
    drop(hub);
    tokio::time::sleep(Duration::from_millis(10)).await;
    assert!(!connected_to_hub(&transport), "reconnecting");
    let back = {
        let stop = transport.stop();
        tokio::pin!(stop);
        tokio::select! {
            biased;
            _ = &mut stop => panic!("the stop did not wait for the close"),
            () = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
        assert!(
            transport.closed_on_purpose(),
            "the stop closed the lost socket"
        );
        let reconnected = async {
            let back = dialled.recv().await.expect("the reconnect dials");
            hub_accept(&back.hub, [0x10; 6]).await;
            let mut states = transport.state_tx.subscribe();
            let up = states.wait_for(|state| *state == ScConnectionState::Connected);
            up.await.expect("the transport is there");
            back
        };
        let back = tokio::select! {
            biased;
            _ = &mut stop => panic!("the stop did not wait for the close"),
            back = reconnected => back,
        };
        assert!(
            !transport.closed_on_purpose(),
            "the reconnect cleared the running stop's mark"
        );
        back
    };
    assert!(
        !transport.closed_on_purpose(),
        "the cancelled stop leaves the link running"
    );
    relay(&back.hub).await;
    let npdu = tokio::time::timeout(Duration::from_secs(1), received.recv())
        .await
        .expect("the link receives again")
        .expect("the queue is open");
    assert_eq!(&npdu.npdu[..], &[0x01, 0x00]);

    // A real failure: the hub goes, and the one dial left fails.
    drop(back);
    let end = tokio::time::timeout(Duration::from_secs(10), received.recv()).await;
    assert!(end.expect("the queue closes").is_none());
    assert!(!transport.closed_on_purpose(), "the end reads as a failure");
}
