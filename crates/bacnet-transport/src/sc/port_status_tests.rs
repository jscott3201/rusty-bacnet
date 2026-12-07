//! What an SC transport lends its Network Port (#2852): the settings it
//! started with, the hub connector's state as the link moves, the VMAC its
//! connection used, and the disconnect wait's range and effect.
use std::time::Duration;

use bacnet_types::enums::ScHubConnectorState as State;
use tokio::time::Instant;

use crate::port::TransportPort;
use crate::sc::close_test_support::recorder;
use crate::sc::data_attribute_tests::hub_accept;
use crate::sc::{ScReconnectConfig, ScTransport, WebSocketPort};
use crate::sc_frame::{ScFunction, ScMessage, decode_sc_message, encode_sc_message};

const NODE_VMAC: [u8; 6] = [0x01; 6];

/// Read until the Disconnect-Request, past any heartbeat.
async fn disconnect_request(hub: &crate::sc::LoopbackWebSocket) -> ScMessage {
    loop {
        let data = hub.recv().await.unwrap();
        let message = decode_sc_message(&data).unwrap();
        if message.function == ScFunction::DisconnectRequest {
            return message;
        }
    }
}

/// The view follows the link: nothing before start, the settings and the
/// primary hub once connected, and no connection after a stop, which keeps
/// the VMAC last used.
#[tokio::test(start_paused = true)]
async fn the_view_follows_the_link() {
    let (socket, probe) = recorder();
    let mut transport = ScTransport::new(socket, NODE_VMAC)
        .with_device_uuid([1; 16])
        .with_hub_uris("wss://hub.example/", "")
        .with_disconnect_wait(Duration::from_secs(4))
        .with_reconnect(ScReconnectConfig {
            initial_delay_ms: 2_000,
            max_delay_ms: 90_000,
            max_retries: None,
        });
    let port = transport.sc_port_status().expect("an SC link lends a view");
    assert_eq!(port.hub_connector_state(), State::NO_HUB_CONNECTION);
    assert_eq!((port.vmac(), port.settings()), (None, None));

    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    let _rx = started.unwrap();
    assert_eq!(port.hub_connector_state(), State::CONNECTED_TO_PRIMARY);
    assert_eq!(port.vmac(), Some(NODE_VMAC));
    let settings = port.settings().expect("recorded at start");
    assert_eq!(settings.primary_hub_uri, "wss://hub.example/");
    assert_eq!(settings.failover_hub_uri, "");
    assert!(settings.reconnects);
    assert_eq!(settings.minimum_reconnect, Duration::from_secs(2));
    assert_eq!(settings.maximum_reconnect, Duration::from_secs(90));
    assert_eq!(settings.connect_wait, Duration::from_secs(10));
    assert_eq!(settings.disconnect_wait, Duration::from_secs(4));
    assert_eq!(settings.heartbeat, Duration::from_secs(30));
    assert_eq!(settings.device_uuid, [1; 16]);
    assert!(!settings.direct_initiate);
    assert_eq!(settings.direct_accept_uris, None);

    let hub = probe.hub;
    let answer = tokio::spawn(async move {
        let request = disconnect_request(&hub).await;
        let ack = ScMessage {
            function: ScFunction::DisconnectAck,
            message_id: request.message_id,
            originating_vmac: None,
            destination_vmac: None,
            dest_options: Vec::new(),
            data_options: Vec::new(),
            payload: bytes::Bytes::new(),
        };
        let mut buf = bytes::BytesMut::new();
        encode_sc_message(&mut buf, &ack);
        hub.send(&buf).await.unwrap();
        hub
    });
    transport.stop().await.unwrap();
    let _hub = answer.await.unwrap();
    assert_eq!(port.hub_connector_state(), State::NO_HUB_CONNECTION);
    assert_eq!(port.vmac(), Some(NODE_VMAC));
}

/// The disconnect wait takes 1 to 300 seconds; start refuses another
/// before it touches the socket.
#[tokio::test(start_paused = true)]
async fn the_disconnect_wait_is_one_to_three_hundred_seconds() {
    for (wait, taken) in [
        (Duration::from_millis(999), false),
        (Duration::from_secs(1), true),
        (Duration::from_secs(300), true),
        (Duration::from_secs(301), false),
    ] {
        let (socket, probe) = recorder();
        let mut transport = ScTransport::new(socket, NODE_VMAC)
            .with_device_uuid([1; 16])
            .with_disconnect_wait(wait);
        assert_eq!(transport.disconnect_wait(), wait);
        if taken {
            let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
            started.unwrap();
            transport.abort();
        } else {
            let error = transport.start().await.unwrap_err();
            assert!(error.to_string().contains("1 to 300 seconds"), "{error}");
        }
    }
}

/// A longer disconnect wait holds a stop for a hub that answers late: past
/// the 1 s default, within the wait and the stop's own 2 s budget.
#[tokio::test(start_paused = true)]
async fn a_stop_waits_as_long_as_the_disconnect_wait_says() {
    let (socket, probe) = recorder();
    let mut transport = ScTransport::new(socket, NODE_VMAC)
        .with_device_uuid([1; 16])
        .with_disconnect_wait(Duration::from_secs(3));
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    let _rx = started.unwrap();
    let hub = probe.hub;
    let closes = probe.closes;
    let answer = tokio::spawn(async move {
        let request = disconnect_request(&hub).await;
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert!(closes.lock().unwrap().is_empty(), "closed before the ACK");
        let ack = ScMessage {
            function: ScFunction::DisconnectAck,
            message_id: request.message_id,
            originating_vmac: None,
            destination_vmac: None,
            dest_options: Vec::new(),
            data_options: Vec::new(),
            payload: bytes::Bytes::new(),
        };
        let mut buf = bytes::BytesMut::new();
        encode_sc_message(&mut buf, &ack);
        hub.send(&buf).await.unwrap();
        (hub, closes)
    });
    let began = Instant::now();
    transport.stop().await.unwrap();
    let took = began.elapsed();
    assert!(
        took >= Duration::from_millis(1_500) && took < Duration::from_secs(2),
        "{took:?}"
    );
    let (_hub, closes) = answer.await.unwrap();
    assert_eq!(*closes.lock().unwrap(), [Some(1000)]);
}
