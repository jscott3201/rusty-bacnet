//! When a stop makes the link read as closed on purpose (#3160): from the
//! Disconnect-Request on, since the receive task then ends at the hub's
//! answer, or at the hub's close, without a reconnect, so its queue can
//! close while the stop still waits, or after it is cancelled. A stop
//! cancelled before its goodbye goes out leaves the link running. Tokio's
//! paused clock and sockets that record each close.
use std::time::Duration;

use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;

use super::disconnect_wait_tests::{disconnect_request, send_ack};
use crate::port::{ReceivedNpdu, TransportPort};
use crate::sc::close_test_support::{Probe, Recorder, recorder};
use crate::sc::data_attribute_tests::hub_accept;
use crate::sc::{ScTransport, WebSocketPort};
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
