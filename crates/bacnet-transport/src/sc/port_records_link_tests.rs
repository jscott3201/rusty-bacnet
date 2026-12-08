//! The hub connection records a link lends its Network Port (#2852), as
//! the link moves: connect, the hub's close, a failed reconnect, failover,
//! the primary's restore, a stop, and giving up.
use bacnet_types::constructed::{BACnetSCHubConnection, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::{ScConnectionState as RowState, ScHubConnectorState};
use bacnet_types::primitives::{Date, Time};
use bacnet_types::sc_port::ScPortStatus;

use super::*;

const NOON: (Date, Time) = (
    Date {
        year: 126,
        month: 12,
        day: 7,
        day_of_week: 1,
    },
    Time {
        hour: 12,
        minute: 0,
        second: 0,
        hundredths: 0,
    },
);

/// State, whether each time is set, and the error code, of `hub`'s record.
fn record(port: &dyn ScPortStatus, hub: ScActiveHub) -> (RowState, bool, bool, Option<ErrorCode>) {
    let record = port.hub_connection(hub);
    if let Some((class, _)) = record.error {
        assert_eq!(class, ErrorClass::COMMUNICATION);
        let details = record
            .error_details
            .as_deref()
            .expect("an error has details");
        // Never the text of the error, which a peer may have written.
        assert!(!details.is_empty() && !details.contains("fixture"));
    } else {
        assert_eq!(record.error_details, None);
    }
    (
        record.connection_state,
        record.connect_timestamp != UNSPECIFIED_DATE_TIME,
        record.disconnect_timestamp != UNSPECIFIED_DATE_TIME,
        record.error.map(|(_, code)| code),
    )
}

#[tokio::test(start_paused = true)]
async fn the_hub_records_follow_failover_and_the_primarys_restore() {
    let (client, primary_hub) = LoopbackWebSocket::pair();
    let primary_up = Arc::new(AtomicBool::new(false));
    let (primary_tx, mut primary_dials) = mpsc::unbounded_channel();
    let (failover_tx, mut failover_dials) = mpsc::unbounded_channel();
    let mut transport = ScTransport::new(client, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_connect_timeout_ms(100)
        .with_reconnect(ScReconnectConfig {
            initial_delay_ms: 25,
            max_delay_ms: 25,
            max_retries: Some(1),
        })
        .with_connector(connector(primary_up.clone(), primary_tx))
        .with_failover_connector(connector(Arc::new(AtomicBool::new(true)), failover_tx));
    let port = transport.sc_port_status().unwrap();
    let port = port.as_ref();
    let mut events = transport.connection_events();
    let (rx, ()) = tokio::join!(transport.start(), hub_accept(&primary_hub, PRIMARY));
    let _rx = rx.unwrap();
    assert_eq!(
        next(&mut events).await,
        connected(ScActiveHub::Primary, PRIMARY)
    );
    // Connected before any clock was lent: the time comes with the clock.
    assert_eq!(
        record(port, ScActiveHub::Primary),
        (RowState::CONNECTED, false, false, None)
    );
    port.lend_clock(Box::new(|_| Some(NOON)));
    assert_eq!(
        port.hub_connection(ScActiveHub::Primary).connect_timestamp,
        NOON
    );
    assert_eq!(
        port.hub_connection(ScActiveHub::Failover),
        BACnetSCHubConnection::NEVER
    );

    // The hub's Disconnect-Request is an end in order.
    send(
        &primary_hub,
        &message(ScFunction::DisconnectRequest, 0x4242, Vec::new()),
    )
    .await;
    assert!(matches!(
        next(&mut events).await,
        ScEvent::Disconnected { .. }
    ));
    assert_eq!(
        record(port, ScActiveHub::Primary),
        (RowState::NOT_CONNECTED, true, true, None)
    );
    drop(primary_hub);

    // The reconnect to the primary fails, and the failover hub takes over.
    while next(&mut events).await != ScEvent::FailoverEngaged {}
    let failed = (
        RowState::FAILED_TO_CONNECT,
        true,
        true,
        Some(ErrorCode::OTHER),
    );
    assert_eq!(record(port, ScActiveHub::Primary), failed);
    let failover_hub = failover_dials.recv().await.unwrap();
    hub_accept(&failover_hub, FAILOVER).await;
    assert_eq!(
        next(&mut events).await,
        connected(ScActiveHub::Failover, FAILOVER)
    );
    assert_eq!(
        record(port, ScActiveHub::Failover),
        (RowState::CONNECTED, true, false, None)
    );
    assert_eq!(record(port, ScActiveHub::Primary), failed);
    assert_eq!(
        port.hub_connector_state(),
        ScHubConnectorState::CONNECTED_TO_FAILOVER
    );

    // The primary comes back: its record is a connection again, and the
    // failover hub's ends in order though no event says it disconnected.
    primary_up.store(true, Ordering::SeqCst);
    let primary_hub = primary_dials.recv().await.unwrap();
    hub_accept(&primary_hub, PRIMARY).await;
    assert_eq!(next(&mut events).await, ScEvent::PrimaryRestored);
    assert_eq!(
        next(&mut events).await,
        connected(ScActiveHub::Primary, PRIMARY)
    );
    assert_eq!(
        record(port, ScActiveHub::Primary),
        (RowState::CONNECTED, true, true, None)
    );
    assert_eq!(
        record(port, ScActiveHub::Failover),
        (RowState::NOT_CONNECTED, true, true, None)
    );

    // A stop is a disconnect like any other, and the records outlive it.
    transport.stop().await.unwrap();
    assert_eq!(
        record(port, ScActiveHub::Primary),
        (RowState::NOT_CONNECTED, true, true, None)
    );
    assert_eq!(
        port.hub_connector_state(),
        ScHubConnectorState::NO_HUB_CONNECTION
    );
    drop((primary_hub, failover_hub));
}

/// A link that gave up shows its last attempt's failure, and with no clock
/// lent, no dates.
#[tokio::test(start_paused = true)]
async fn giving_up_leaves_the_last_failure_in_the_record() {
    let (tx, _hubs) = mpsc::unbounded_channel();
    let reconnect = ScReconnectConfig {
        initial_delay_ms: 25,
        max_delay_ms: 25,
        max_retries: Some(2),
    };
    let (transport, _rx, hub, mut events) =
        started(reconnect, connector(Arc::new(AtomicBool::new(false)), tx)).await;
    let port = transport.sc_port_status().unwrap();
    hub_closes(hub, &mut events).await;
    while next(&mut events).await != (ScEvent::ReconnectGaveUp { attempts: 2 }) {}
    assert_eq!(
        record(port.as_ref(), ScActiveHub::Primary),
        (
            RowState::FAILED_TO_CONNECT,
            false,
            false,
            Some(ErrorCode::OTHER)
        )
    );
    assert_eq!(
        port.hub_connection(ScActiveHub::Failover),
        BACnetSCHubConnection::NEVER
    );
    assert_eq!(
        port.hub_connector_state(),
        ScHubConnectorState::NO_HUB_CONNECTION
    );
    transport.stop().await.unwrap();
}

/// A hub that stops answering ends the record with an error and the code
/// for a lost heartbeat.
#[tokio::test(start_paused = true)]
async fn a_lost_hub_ends_the_record_with_an_error() {
    let (tx, _hubs) = mpsc::unbounded_channel();
    let reconnect = ScReconnectConfig {
        initial_delay_ms: 25,
        max_delay_ms: 25,
        max_retries: Some(1),
    };
    let (transport, _rx, hub, mut events) =
        started(reconnect, connector(Arc::new(AtomicBool::new(false)), tx)).await;
    let port = transport.sc_port_status().unwrap();
    drop(hub);
    assert!(matches!(
        next(&mut events).await,
        ScEvent::Disconnected { .. }
    ));
    let (state, _, _, code) = record(port.as_ref(), ScActiveHub::Primary);
    assert_eq!(state, RowState::DISCONNECTED_WITH_ERRORS);
    assert!(code.is_some());
    transport.stop().await.unwrap();
}

/// A start that never connects leaves the records as they were before it.
#[tokio::test(start_paused = true)]
async fn a_failed_start_leaves_the_records_as_never_connected() {
    let (client, _hub) = LoopbackWebSocket::pair();
    let mut transport = ScTransport::new(client, [0x01; 6])
        .with_device_uuid([1; 16])
        .with_connect_timeout_ms(200);
    let port = transport.sc_port_status().unwrap();
    assert_eq!(
        port.hub_connection(ScActiveHub::Primary),
        BACnetSCHubConnection::NEVER
    );
    assert!(transport.start().await.is_err());
    assert_eq!(
        port.hub_connection(ScActiveHub::Primary),
        BACnetSCHubConnection::NEVER
    );
    assert!(port.direct_connections().is_empty());
}
