//! A start whose first connect fails, or that is dropped while it
//! connects, keeps nothing of it (#3027): no connection and no NPDU
//! admission, a link status and a lent port view that read as never
//! connected, and the VMAC it was given. The start used the hub socket, so
//! a later start, a send and a direct listener's registration are refused
//! as closed for good.

use bacnet_npdu::NpduLimits;
use bacnet_types::enums::{ErrorClass, ErrorCode, ScHubConnectorState};
use bacnet_types::error::{Error, Lifecycle};
use bacnet_types::sc_port::ScPortStatus;
use bytes::{Bytes, BytesMut};

use crate::port::TransportPort;
use crate::sc::{
    DEFAULT_MAX_APDU_LENGTH, LoopbackWebSocket, ScActiveHub, ScConnectError, ScConnectionState,
    ScEvent, ScTransport, WebSocketPort,
};
use crate::sc_frame::{ScFunction, ScMessage, Vmac, decode_sc_message, encode_sc_message};

const NODE_VMAC: Vmac = [0x01; 6];

/// Answer the Connect-Request on `hub` with a NAK carrying `error_code`.
async fn refuse_connect(hub: &LoopbackWebSocket, error_code: ErrorCode) {
    let request = decode_sc_message(&hub.recv().await.unwrap()).unwrap();
    assert_eq!(request.function, ScFunction::ConnectRequest);
    let mut payload = vec![ScFunction::ConnectRequest.to_raw(), 0x01, 0x00];
    payload.extend_from_slice(&ErrorClass::COMMUNICATION.to_raw().to_be_bytes());
    payload.extend_from_slice(&error_code.to_raw().to_be_bytes());
    let nak = ScMessage {
        function: ScFunction::Result,
        message_id: request.message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::from(payload),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &nak);
    hub.send(buf.freeze()).await.unwrap();
}

/// What a transport whose start failed reads: as one never started, but
/// with its hub socket used.
fn assert_never_connected(transport: &ScTransport<LoopbackWebSocket>, port: &dyn ScPortStatus) {
    assert!(transport.connection().is_none(), "a connection was kept");
    assert!(transport.npdu_admission.is_none(), "an admission was kept");
    assert!(transport.ws.lock().unwrap().is_none(), "the start used it");
    assert!(transport.ws_shared.is_none());
    assert!(transport.recv_task.lock().unwrap().is_none());
    assert_eq!(transport.local_mac(), NODE_VMAC);
    assert_eq!(transport.egress_apdu_limit(), DEFAULT_MAX_APDU_LENGTH);
    assert_eq!(transport.max_npdu(), NpduLimits::default());
    assert_eq!(transport.npdu_drop_counts(), Default::default());
    let status = transport.connection_status();
    assert_eq!(status.state, ScConnectionState::Disconnected);
    assert_eq!(status.active_hub, None);
    assert_eq!((status.hub_vmac, status.vmac), (None, None));
    assert_eq!((status.heartbeat_age, status.heartbeat_rtt), (None, None));
    assert!(transport.tls_session().is_none());
    // The view a Network Port is lent reads as before a start (#2852).
    let state = port.hub_connector_state();
    assert_eq!(state, ScHubConnectorState::NO_HUB_CONNECTION);
    assert_eq!((port.vmac(), port.settings()), (None, None));
}

/// The refusal of a start, a send or a registration after a start that
/// failed: closed for good, saying why and what to do.
fn assert_used_up<T: std::fmt::Debug>(started: Result<T, Error>) {
    let error = started.expect_err("the transport started again");
    let text = error.to_string();
    assert!(
        matches!(error, Error::State(Lifecycle::Closed, _)),
        "{error:?}"
    );
    assert!(
        text.contains("start failed") && text.contains("a new transport is needed"),
        "{text}"
    );
}

/// A send after the failed start, to one node or to all, is refused as
/// the start is.
async fn assert_sends_refused(transport: &ScTransport<LoopbackWebSocket>) {
    assert_used_up(transport.send_unicast(&[0x01, 0x00], &[0x20; 6]).await);
    assert_used_up(transport.send_broadcast(&[0x01, 0x00]).await);
}

/// Drop `transport`'s start once `hubs` is done, while it waits for an
/// answer to its last Connect-Request.
async fn drop_start_after(
    transport: &mut ScTransport<LoopbackWebSocket>,
    hubs: impl std::future::Future<Output = ()>,
) {
    let start = transport.start();
    tokio::pin!(start);
    tokio::select! {
        started = &mut start => panic!("the start ended: {started:?}"),
        () = hubs => {}
    }
}

/// The issue's case: a hub that refuses the Connect-Request. The failed
/// start keeps no connection, and the next start is refused as closed. A
/// duplicate-VMAC refusal draws another VMAC for a retry, which the start
/// doesn't make, so the transport keeps the one it was given.
#[tokio::test(start_paused = true)]
async fn a_refused_connect_keeps_nothing_and_the_next_start_is_closed() {
    for code in [
        ErrorCode::NOT_A_BACNET_SC_HUB,
        ErrorCode::NODE_DUPLICATE_VMAC,
    ] {
        let (socket, hub) = LoopbackWebSocket::pair();
        let mut transport = ScTransport::new(socket, NODE_VMAC)
            .with_device_uuid([1; 16])
            .with_hub_uris("wss://hub.example/", "");
        let port = transport.sc_port_status().expect("an SC link lends a view");
        let (started, ()) = tokio::join!(transport.start(), refuse_connect(&hub, code));
        let error = started.expect_err("the hub refused");
        let Some(ScConnectError::HandshakeNak {
            duplicate_vmac_reseeded,
            ..
        }) = ScConnectError::from_error(&error)
        else {
            panic!("{error:?}");
        };
        // The redrawn VMAC is not kept, though one was drawn.
        let duplicate = code == ErrorCode::NODE_DUPLICATE_VMAC;
        assert_eq!(*duplicate_vmac_reseeded, duplicate);
        assert_never_connected(&transport, &*port);

        assert_used_up(transport.start().await);
        assert_sends_refused(&transport).await;
        assert_never_connected(&transport, &*port);
        assert!(hub.recv().await.is_err(), "the start let go of the socket");
        // A stop still ends it, and a start after that says so.
        transport.stop().await.unwrap();
        let error = transport.start().await.unwrap_err();
        assert!(error.to_string().contains("was stopped"), "{error}");
    }
}

/// Refused by both hubs: the failover hub it tried isn't reported as the
/// active one, though the events stay sent, and the next start is refused
/// as closed.
#[tokio::test(start_paused = true)]
async fn a_start_both_hubs_refuse_keeps_nothing_and_the_next_start_is_closed() {
    let (primary, primary_hub) = LoopbackWebSocket::pair();
    let (failover, failover_hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(primary, NODE_VMAC)
        .with_device_uuid([1; 16])
        .with_failover(failover);
    let port = transport.sc_port_status().expect("an SC link lends a view");
    let mut events = transport.connection_events();
    let hubs = async {
        refuse_connect(&primary_hub, ErrorCode::NOT_A_BACNET_SC_HUB).await;
        refuse_connect(&failover_hub, ErrorCode::NOT_A_BACNET_SC_HUB).await;
    };
    let (started, ()) = tokio::join!(transport.start(), hubs);
    started.expect_err("both hubs refused");

    let failed = |event: ScEvent, hub: ScActiveHub| match event {
        ScEvent::ConnectFailed { hub: on, .. } => on == hub,
        _ => false,
    };
    assert!(failed(events.try_recv().unwrap(), ScActiveHub::Primary));
    assert_eq!(events.try_recv().unwrap(), ScEvent::FailoverEngaged);
    assert!(failed(events.try_recv().unwrap(), ScActiveHub::Failover));
    assert!(events.try_recv().is_err(), "nothing more was sent");
    assert_never_connected(&transport, &*port);
    assert!(transport.failover_ws.lock().unwrap().is_none());

    assert_used_up(transport.start().await);
    assert_never_connected(&transport, &*port);
}

/// A start dropped while it waits for the Connect-Accept keeps nothing
/// either: its state reads Disconnected rather than Connecting, the port's
/// settings, kept from the start's beginning, are taken back, and a stop
/// leaves the state Disconnected.
#[tokio::test(start_paused = true)]
async fn a_start_dropped_while_it_waits_keeps_nothing() {
    let (socket, hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(socket, NODE_VMAC).with_device_uuid([1; 16]);
    let port = transport.sc_port_status().expect("an SC link lends a view");
    let states = transport.connection_state_changes();
    drop_start_after(&mut transport, async {
        let request = decode_sc_message(&hub.recv().await.unwrap()).unwrap();
        assert_eq!(request.function, ScFunction::ConnectRequest);
        assert_eq!(*states.borrow(), ScConnectionState::Connecting);
        assert!(port.settings().is_some(), "kept before the handshake");
    })
    .await;
    assert_never_connected(&transport, &*port);
    assert_used_up(transport.start().await);
    assert_sends_refused(&transport).await;

    transport.stop().await.unwrap();
    assert_eq!(*states.borrow(), ScConnectionState::Disconnected);
    assert_eq!(transport.connection_status().active_hub, None);
}

/// Dropped while the failover hub has its Connect-Request: the failover
/// hub isn't left as the active one.
#[tokio::test(start_paused = true)]
async fn a_start_dropped_during_the_failover_attempt_keeps_nothing() {
    let (primary, primary_hub) = LoopbackWebSocket::pair();
    let (failover, failover_hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(primary, NODE_VMAC)
        .with_device_uuid([1; 16])
        .with_failover(failover);
    let port = transport.sc_port_status().expect("an SC link lends a view");
    let monitor = transport.link_monitor();
    drop_start_after(&mut transport, async {
        refuse_connect(&primary_hub, ErrorCode::NOT_A_BACNET_SC_HUB).await;
        let request = decode_sc_message(&failover_hub.recv().await.unwrap()).unwrap();
        assert_eq!(request.function, ScFunction::ConnectRequest);
        let status = monitor.connection_status();
        assert_eq!(status.active_hub, Some(ScActiveHub::Failover));
        assert_eq!(status.state, ScConnectionState::Connecting);
    })
    .await;
    assert_never_connected(&transport, &*port);
    assert_eq!(monitor.connection_status().active_hub, None);
    assert_used_up(transport.start().await);
}

/// A direct listener isn't registered on a transport whose start failed:
/// it is refused as closed, as the start is, before anything binds.
#[cfg(feature = "sc-tls")]
#[tokio::test(start_paused = true)]
async fn a_direct_listener_after_a_failed_start_is_refused_as_closed() {
    use crate::sc_tls::{DirectAcceptConfig, ScNodeTlsConfig};
    use bacnet_test_pki::{Ca, Spec};
    let (socket, hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(socket, NODE_VMAC).with_device_uuid([1; 16]);
    let code = ErrorCode::NOT_A_BACNET_SC_HUB;
    let (started, ()) = tokio::join!(transport.start(), refuse_connect(&hub, code));
    started.expect_err("the hub refused");
    let ca = Ca::new();
    let leaf = ca.leaf(Spec::names(["localhost"]));
    let tls = ScNodeTlsConfig::from_der(vec![ca.der()], leaf.chain(), leaf.key().der()).unwrap();
    let address = "127.0.0.1:0".parse().unwrap();
    let config = DirectAcceptConfig::new(address, NODE_VMAC, [1; 16], tls);
    let registered = transport.with_direct_listener(config).await;
    assert_used_up(registered.map(|_| ()));
}
