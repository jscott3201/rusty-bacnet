//! How a hub's port records (#2852) name an end or a refusal: the first
//! cause kept for a connection attempt stands, each heartbeat retirement
//! has its own error, and what a peer does before it is registered is a
//! failed request while the same thing afterwards ends its connection.
use super::deadline_test_support::{DeadlinePeer, poll_io, request, until};
use super::heartbeat::{Retirement, retire, snapshot, sweep};
use super::heartbeat_test_support::{ClockIo, LiveClient, clients};
use super::port_records::{HEARTBEAT_EXHAUSTED, HEARTBEAT_SEND_FAILED, HEARTBEAT_TIMEOUT};
use super::*;
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState as RowState};
use bacnet_types::sc_port::ScHubFunctionStatus;
use std::sync::atomic::AtomicU16;
use std::time::Duration;

const WAIT: Duration = Duration::from_secs(10);

/// The hub writes the NAK of a refusal, or of a malformed request, into a
/// sink that takes nothing, and the Connect wait runs out meanwhile. The
/// attempt was counted as a timeout, and its entry still says why the
/// request was refused.
#[tokio::test(start_paused = true)]
async fn a_timeout_does_not_replace_the_cause_already_kept() {
    let collision = (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC);
    let Message::Binary(whole) = request([3; 6], [3; 16]) else {
        unreachable!()
    };
    let short = Message::Binary(whole[..whole.len() - 1].to_vec().into());
    let cases = [
        // The hub's own VMAC (`DeadlinePeer` serves as 0x10): a collision.
        (
            request([0x10; 6], [1; 16]),
            "Connect-Request refused",
            Some(collision),
        ),
        (short, "malformed Connect-Request", None),
    ];
    for (frame, details, error) in cases {
        let clients = clients();
        let mut peer = DeadlinePeer::new(clients.clone(), WAIT).await;
        // Nothing the hub writes to this peer gets out.
        let stalled = peer.sink.clone().lock_owned().await;
        poll_io(peer.ws.send(frame)).await.unwrap();
        until!(|| !clients.port.failed_requests().is_empty()).await;
        tokio::time::advance(WAIT + Duration::from_millis(1)).await;
        until!(|| clients.outcomes.snapshot().connect_timeouts == 1).await;
        let failed = clients.port.failed_requests();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].error_details.as_deref(), Some(details));
        if let Some(error) = error {
            assert_eq!(failed[0].error, error);
            assert_eq!(failed[0].peer_vmac, Some([0x10; 6]));
        }
        drop(stalled);
    }
}

/// With nothing kept for the attempt, the wait running out is the cause.
#[tokio::test(start_paused = true)]
async fn a_silent_peer_is_kept_as_a_timeout() {
    let clients = clients();
    let _peer = DeadlinePeer::new(clients.clone(), WAIT).await;
    tokio::time::advance(WAIT + Duration::from_millis(1)).await;
    until!(|| !clients.port.failed_requests().is_empty()).await;
    let failed = clients.port.failed_requests();
    assert_eq!(
        failed[0].error,
        (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)
    );
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("no Connect-Request in time")
    );
}

/// A frame that is not binary, and a socket that fails, where the
/// Connect-Request was due: each is a failed request, as at the direct
/// listener.
#[tokio::test(start_paused = true)]
async fn a_fault_before_registration_is_a_failed_request() {
    let clients = clients();
    let mut peer = DeadlinePeer::new(clients.clone(), WAIT).await;
    poll_io(peer.ws.send(Message::Text("no".into())))
        .await
        .unwrap();
    until!(|| !clients.port.failed_requests().is_empty()).await;
    let failed = clients.port.failed_requests();
    assert_eq!(
        failed[0].error,
        (ErrorClass::COMMUNICATION, ErrorCode::OTHER)
    );
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("the first message was not a Connect-Request")
    );

    let clients = self::clients();
    let mut peer = DeadlinePeer::new(clients.clone(), WAIT).await;
    // The TCP stream ends with no TLS or WebSocket close.
    let tcp = peer.ws.get_mut().get_mut().0;
    poll_io(tokio::io::AsyncWriteExt::shutdown(tcp))
        .await
        .unwrap();
    until!(|| !clients.port.failed_requests().is_empty()).await;
    let failed = clients.port.failed_requests();
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("the connection failed before a Connect-Request")
    );
    assert!(clients.port.connections().is_empty());
}

/// A registered node's second Connect-Request, and a frame of its that is
/// not binary, end its connection with an error and are no failed request:
/// the node's request to connect succeeded (Addendum 135-2020cc, Clause
/// 12.56.Y23 lists requests that did not).
#[tokio::test(start_paused = true)]
async fn a_registered_nodes_fault_ends_its_record_and_is_no_failed_request() {
    for second in [request([1; 6], [1; 16]), Message::Text("no".into())] {
        let clients = clients();
        let mut peer = DeadlinePeer::new(clients.clone(), WAIT).await;
        poll_io(peer.ws.send(request([1; 6], [1; 16])))
            .await
            .unwrap();
        assert!(matches!(peer.next().await, Message::Binary(accept) if accept[0] == 7));
        assert_eq!(
            clients.port.connections()[0].connection_state,
            RowState::CONNECTED
        );
        poll_io(peer.ws.send(second)).await.unwrap();
        until!(|| clients.port.connections()[0].connection_state != RowState::CONNECTED).await;
        let record = &clients.port.connections()[0];
        assert_eq!(record.connection_state, RowState::DISCONNECTED_WITH_ERRORS);
        assert_eq!(
            record.error,
            Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER))
        );
        assert!(clients.port.failed_requests().is_empty());
    }
}

/// Each way the heartbeat retires a client names itself in the record: no
/// ACK in time, a request that could not be sent, and the hub's own
/// generation counter running out.
#[tokio::test]
async fn each_heartbeat_retirement_has_its_own_error() {
    let cases = [
        (Retirement::AckTimeout, HEARTBEAT_TIMEOUT),
        (Retirement::SendFailed, HEARTBEAT_SEND_FAILED),
        (Retirement::GenerationExhausted, HEARTBEAT_EXHAUSTED),
    ];
    let errors: Vec<_> = cases.iter().map(|case| case.1).collect();
    assert_eq!(errors[0].0, (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT));
    assert_eq!(errors[1].0, (ErrorClass::COMMUNICATION, ErrorCode::OTHER));
    assert_eq!(errors[2].0, (ErrorClass::DEVICE, ErrorCode::INTERNAL_ERROR));
    assert!(errors[0].1 != errors[1].1 && errors[1].1 != errors[2].1);
    for (reason, (error, details)) in cases {
        let clients = clients();
        let mut live = LiveClient::connect(clients.clone(), [0x22; 6]).await;
        live.idle().await;
        let clock = ClockIo(AtomicU64::new(100_000));
        sweep(&clients, &AtomicU16::new(1), &clock).await;
        assert_eq!(live.recv().await.message_id, 1);
        let policy = super::heartbeat_test_support::ack_bound_policy();
        let attempt = snapshot(&clients, 106_000, policy).await.remove(0).0;
        let late = ClockIo(AtomicU64::new(106_000));
        assert!(retire(&clients, &attempt, reason, &late).await);
        let record = &clients.port.connections()[0];
        assert_eq!(record.connection_state, RowState::DISCONNECTED_WITH_ERRORS);
        assert_eq!(record.error, Some(error), "{reason:?}");
        assert_eq!(record.error_details.as_deref(), Some(details));
    }
}
