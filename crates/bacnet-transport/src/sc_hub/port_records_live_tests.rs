//! The hub's records for a Network Port (#2852), over public startup and
//! TLS loopback with frozen Tokio time: what a client's connection, its end
//! and a refused request leave in the view a device lends its port, and
//! what a flood of failed handshakes leaves.
use super::*;
use crate::sc_hub::deadline_test_support::{ClientWs, poll_io, request, until};
use crate::sc_hub::site_test_support::{Site, connect, until_clients};
use crate::sc_tls::boxed;
use bacnet_types::constructed::{BACnetHostAddress, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::{ErrorClass, ErrorCode, ScConnectionState as RowState};
use futures_util::SinkExt;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::ClientRequestBuilder;

async fn start(site: &Site) -> ScHub {
    ScHub::start("127.0.0.1:0", site.hub(), [0xAA; 6], [0xAA; 16])
        .await
        .unwrap()
}

/// TLS and the hub upgrade, with no Connect-Request sent yet.
async fn upgraded(client: &Arc<rustls::ClientConfig>, hub: &ScHub) -> ClientWs {
    let address = hub.local_addr().unwrap();
    poll_io(boxed(|| async {
        let tcp = crate::port_ownership::connect_loopback(address).await;
        tcp.set_nodelay(true).unwrap();
        let tls = tokio_rustls::TlsConnector::from(client.clone())
            .connect(ServerName::try_from("localhost").unwrap(), tcp)
            .await
            .unwrap();
        let uri = format!("wss://localhost:{}", address.port());
        let request = ClientRequestBuilder::new(uri.parse().unwrap())
            .with_sub_protocol(crate::sc_frame::BACNET_SC_HUB_SUBPROTOCOL);
        tokio_tungstenite::client_async(request, tls)
            .await
            .unwrap()
            .0
    }))
    .await
}

/// A registered client reads CONNECTED with its address and what it
/// claimed. A Disconnect-Request ends its record in order; a client the
/// hub closes for a frame that is not binary ends with an error. The hub
/// reads enabled until it stops, and the view outlives it.
#[tokio::test(start_paused = true)]
async fn the_view_follows_the_hubs_clients() {
    let site = Site::new();
    let mut hub = start(&site).await;
    let view = hub.port_status();
    assert!(view.enabled());
    assert!(view.connections().is_empty());

    let mut first = connect(&site.client(), &hub, 1).await;
    let mut second = connect(&site.client(), &hub, 2).await;
    let records = view.connections();
    assert_eq!(records.len(), 2);
    let record = &records[0];
    assert_eq!(record.connection_state, RowState::CONNECTED);
    assert_eq!((record.peer_vmac, record.peer_uuid), ([1; 6], [1; 16]));
    let local = first.get_ref().get_ref().0.local_addr().unwrap();
    assert_eq!(record.peer_address.host, BACnetHostAddress::Ip(local.ip()));
    assert_eq!(record.peer_address.port, local.port());
    // No clock was lent.
    assert_eq!(record.connect_timestamp, UNSPECIFIED_DATE_TIME);
    assert_eq!((record.error, &record.error_details), (None, &None));

    // Disconnect-Request, message id 7: answered, and the record ends in order.
    poll_io(first.send(Message::Binary(vec![8, 0, 0, 7].into())))
        .await
        .unwrap();
    until_clients(&hub, 1).await;
    let records = view.connections();
    assert_eq!(records[1].peer_vmac, [1; 6], "an end moves to the back");
    assert_eq!(records[1].connection_state, RowState::NOT_CONNECTED);
    assert_eq!(records[1].error, None);

    // A text frame is the client's fault.
    poll_io(second.send(Message::Text("no".into())))
        .await
        .unwrap();
    until_clients(&hub, 0).await;
    let record = &view.connections()[1];
    assert_eq!(record.peer_vmac, [2; 6]);
    assert_eq!(record.connection_state, RowState::DISCONNECTED_WITH_ERRORS);
    assert_eq!(
        record.error,
        Some((ErrorClass::COMMUNICATION, ErrorCode::OTHER))
    );
    assert!(record.error_details.is_some());
    assert!(view.failed_requests().is_empty());

    hub.stop().await;
    assert!(!view.enabled());
    drop(hub);
    assert_eq!(view.connections().len(), 2);
}

/// A client still registered when the hub stops has its record ended, in
/// order: the registry lets every client go.
#[tokio::test(start_paused = true)]
async fn a_stop_ends_every_record() {
    let site = Site::new();
    let mut hub = start(&site).await;
    let view = hub.port_status();
    let _client = connect(&site.client(), &hub, 1).await;
    hub.stop().await;
    let records = view.connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].connection_state, RowState::NOT_CONNECTED);
}

/// A Connect-Request the hub refuses is kept with the VMAC and UUID it
/// claimed and the error of its NAK, and leaves the incumbent's record
/// alone. A malformed one is kept with its NAK's error and no claim.
#[tokio::test(start_paused = true)]
async fn a_refused_request_is_kept_with_its_claim() {
    let site = Site::new();
    let mut hub = start(&site).await;
    let view = hub.port_status();
    let _incumbent = connect(&site.client(), &hub, 1).await;

    // Another device (UUID 2) claims the incumbent's VMAC.
    let mut contender = upgraded(&site.client(), &hub).await;
    poll_io(contender.send(request([1; 6], [2; 16])))
        .await
        .unwrap();
    until!(|| !view.failed_requests().is_empty()).await;
    let failed = view.failed_requests();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].peer_vmac, Some([1; 6]));
    assert_eq!(failed[0].peer_uuid, Some([2; 16]));
    assert_eq!(
        failed[0].error,
        (ErrorClass::COMMUNICATION, ErrorCode::NODE_DUPLICATE_VMAC)
    );
    let local = contender.get_ref().get_ref().0.local_addr().unwrap();
    assert_eq!(failed[0].peer_address.port, local.port());
    assert_eq!(failed[0].timestamp, UNSPECIFIED_DATE_TIME);
    let records = view.connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].connection_state, RowState::CONNECTED);

    // A Connect-Request one octet short: the same source, so it takes the
    // entry's place.
    let mut malformed = upgraded(&site.client(), &hub).await;
    let Message::Binary(wire) = request([3; 6], [3; 16]) else {
        unreachable!()
    };
    let short = wire[..wire.len() - 1].to_vec();
    poll_io(malformed.send(Message::Binary(short.into())))
        .await
        .unwrap();
    let port = malformed.get_ref().get_ref().0.local_addr().unwrap().port();
    until!(|| view.failed_requests()[0].peer_address.port == port).await;
    let failed = view.failed_requests();
    assert_eq!(failed.len(), 1);
    assert_eq!((failed[0].peer_vmac, failed[0].peer_uuid), (None, None));
    // One octet short: the error the NAK of such a payload carries.
    assert_eq!(
        failed[0].error,
        (ErrorClass::COMMUNICATION, ErrorCode::MESSAGE_INCOMPLETE)
    );
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("malformed Connect-Request")
    );
    hub.stop().await;
}

/// A peer that sends no Connect-Request in time is kept as a timeout.
#[tokio::test(start_paused = true)]
async fn a_connect_timeout_is_kept() {
    let site = Site::new();
    let mut hub = start(&site).await;
    let view = hub.port_status();
    let _silent = upgraded(&site.client(), &hub).await;
    assert!(view.failed_requests().is_empty());
    tokio::time::advance(ScHubHandshakeTimeouts::default().connect_request()).await;
    until!(|| !view.failed_requests().is_empty()).await;
    let failed = view.failed_requests();
    assert_eq!(
        failed[0].error,
        (ErrorClass::COMMUNICATION, ErrorCode::TIMEOUT)
    );
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("no Connect-Request in time")
    );
    hub.stop().await;
}

/// A flood of connections that fail their TLS handshake, all from one
/// address, leaves one entry, no connection record and a hub that still
/// registers a client.
#[tokio::test(start_paused = true)]
async fn a_flood_of_failed_handshakes_leaves_one_entry() {
    let site = Site::new();
    let mut hub = start(&site).await;
    let view = hub.port_status();
    let address = hub.local_addr().unwrap();
    let tls_error = (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR);
    let at_capacity = (ErrorClass::RESOURCES, ErrorCode::OTHER);
    // A connection that sends what is not a ClientHello and ends its
    // sending side, and its source port.
    let not_tls = || {
        poll_io(async {
            let mut tcp = crate::port_ownership::connect_loopback(address).await;
            let port = tcp.local_addr().unwrap().port();
            // One turned away may be closed already.
            let _ = tcp.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
            let _ = tcp.shutdown().await;
            (tcp, port)
        })
    };
    // The hub keeps a connection it turns away at a cap before it drops
    // it, and a failed TLS handshake before it closes after the alert: once
    // a connection is closed, its failure is in the ring.
    let closed = |mut tcp: tokio::net::TcpStream| {
        poll_io(async move {
            let _ = tcp.read_to_end(&mut Vec::new()).await;
        })
    };
    let mut flood = Vec::new();
    for _ in 0..300 {
        flood.push(not_tls().await);
    }
    let ports: Vec<u16> = flood.iter().map(|(_, port)| *port).collect();
    for (tcp, _) in flood {
        closed(tcp).await;
    }
    // Each has failed. One the hub turned away at a cap is kept as it
    // came, one let in when its handshake fails, which can be after later
    // ones: the entry is one of the flood's, not always the last one's.
    let failed = view.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(ports.contains(&failed[0].peer_address.port), "{failed:?}");
    assert!(
        [tls_error, at_capacity].contains(&failed[0].error),
        "{failed:?}"
    );

    // One more once no handshake is left: let in, it fails as what it is,
    // and its failure is the latest.
    poll_io(async {
        while hub.status().await.handshake_count != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let (tcp, port) = not_tls().await;
    closed(tcp).await;
    let failed = view.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(
        (failed[0].peer_address.port, failed[0].error),
        (port, tls_error)
    );
    assert_eq!((failed[0].peer_vmac, failed[0].peer_uuid), (None, None));
    assert!(view.connections().is_empty());

    let _client = connect(&site.client(), &hub, 1).await;
    assert_eq!(view.connections().len(), 1);
    assert_eq!(view.failed_requests().len(), 1);
    hub.stop().await;
}
