//! The direct listener's failed connection requests (#2852) over real TLS:
//! a Connect-Request it refuses, and connections that never get through
//! the TLS handshake.
use std::net::SocketAddr;

use bacnet_types::constructed::{BACnetSCFailedConnectionRequest, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::ScConnectionState as RowState;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use super::*;

const TLS_ERROR: (ErrorClass, ErrorCode) = (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR);
/// What a connection turned away at a cap is kept as.
const AT_CAPACITY: (ErrorClass, ErrorCode) = (ErrorClass::RESOURCES, ErrorCode::OTHER);

/// A connection to `address` that sends what is not a ClientHello and
/// ends its sending side, and its source port.
async fn not_tls(address: SocketAddr) -> (TcpStream, u16) {
    let mut tcp = crate::port_ownership::connect_loopback(address).await;
    let port = tcp.local_addr().unwrap().port();
    // One turned away may be closed already.
    let _ = tcp.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
    let _ = tcp.shutdown().await;
    (tcp, port)
}

/// Wait until the listener has closed `tcp`. It keeps a connection it
/// turns away at a cap before it drops it, and a failed TLS handshake
/// before it closes after the alert, so the failure is in the ring by then.
async fn closed(mut tcp: TcpStream) {
    let read = tokio::time::timeout(WAIT, tcp.read_to_end(&mut Vec::new())).await;
    assert!(read.is_ok(), "the listener kept the connection open");
}

/// Wait until the listener holds no connection.
async fn idle(f: &Fixture) {
    tokio::time::timeout(WAIT, async {
        while f.local.active_connections() != 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the listener let its connections go");
}

/// Wait until the failed requests satisfy `done`, and return them.
async fn failed_when(
    f: &Fixture,
    done: impl Fn(&[BACnetSCFailedConnectionRequest]) -> bool,
) -> Vec<BACnetSCFailedConnectionRequest> {
    tokio::time::timeout(WAIT, async {
        loop {
            let failed = f.records.failed_requests();
            if done(&failed) {
                return failed;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("failed requests stayed {:?}", f.records.failed_requests()))
}

/// A Connect-Request the listener answers with a NAK is kept with the
/// VMAC and UUID it claimed and the NAK's error. An accepted connection
/// is not a failed request, and a refusal adds no connection record.
#[tokio::test]
async fn a_refused_request_is_kept_with_its_claim() {
    let mut f = Fixture::new(1).await;
    let other = f.ca.node_config(vec!["client".into()]);
    let (_third, accept) = claim(&f.local, other.clone(), THIRD, [3; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    assert!(f.records.failed_requests().is_empty());

    // The listener holds one peer: the next is refused for room.
    let (_refused, refusal) = claim(&f.local, other, REMOTE, [4; 16]).await;
    nak(&refusal, ErrorClass::RESOURCES, ErrorCode::OTHER);
    let failed = failed_when(&f, |failed| !failed.is_empty()).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].peer_vmac, Some(REMOTE));
    assert_eq!(failed[0].peer_uuid, Some([4; 16]));
    assert_eq!(failed[0].error, (ErrorClass::RESOURCES, ErrorCode::OTHER));
    assert_eq!(
        failed[0].error_details.as_deref(),
        Some("Connect-Request refused")
    );
    assert_eq!(failed[0].timestamp, UNSPECIFIED_DATE_TIME);
    let records = f.records.direct_connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].connection_state, RowState::CONNECTED);
    f.stop().await;
}

/// A flood of connections that fail their TLS handshake, all from one
/// address, leaves one entry and no connection record, and the listener
/// still accepts a peer.
#[tokio::test]
async fn a_flood_of_failed_handshakes_leaves_one_entry() {
    let mut f = Fixture::new(1).await;
    let address = f.local.local_addr();
    let mut flood = Vec::new();
    for _ in 0..200 {
        flood.push(not_tls(address).await);
    }
    let ports: Vec<u16> = flood.iter().map(|(_, port)| *port).collect();
    for (tcp, _) in flood {
        closed(tcp).await;
    }
    // Each has failed. The listener lets in one pending handshake at a time
    // and keeps each connection it turns away at the cap as it comes; one
    // let in is kept when its handshake fails, which can be after later
    // ones were turned away. So the entry is one of the flood's, not
    // always the last one's.
    let failed = f.records.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert!(ports.contains(&failed[0].peer_address.port), "{failed:?}");
    assert!(
        [TLS_ERROR, AT_CAPACITY].contains(&failed[0].error),
        "{failed:?}"
    );
    assert_eq!((failed[0].peer_vmac, failed[0].peer_uuid), (None, None));
    assert!(f.records.direct_connections().is_empty());

    // One more once the flood is gone: let in, it fails as what it is, and
    // its failure is the latest.
    idle(&f).await;
    let (tcp, port) = not_tls(address).await;
    closed(tcp).await;
    let failed = f.records.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!(
        (failed[0].peer_address.port, failed[0].error),
        (port, TLS_ERROR)
    );
    assert!(f.records.direct_connections().is_empty());

    idle(&f).await;
    let other = f.ca.node_config(vec!["client".into()]);
    let (_third, accept) = claim(&f.local, other, THIRD, [3; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    assert_eq!(f.records.failed_requests(), failed);
    f.stop().await;
}

/// The entry is the failure the listener met last, not the one of the
/// connection that came last: a connection let in whose handshake fails
/// after a later one was turned away at the cap takes the entry back.
#[tokio::test]
async fn the_entry_is_the_failure_met_last() {
    let mut f = Fixture::new(1).await;
    let address = f.local.local_addr();
    // Let in, it holds the one pending handshake while it sends nothing.
    let mut first = crate::port_ownership::connect_loopback(address).await;
    let first_port = first.local_addr().unwrap().port();
    let (second, second_port) = not_tls(address).await;
    closed(second).await;
    let failed = f.records.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    let entry = (failed[0].peer_address.port, failed[0].error);
    assert_eq!(entry, (second_port, AT_CAPACITY));

    first.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    first.shutdown().await.unwrap();
    closed(first).await;
    let failed = f.records.failed_requests();
    assert_eq!(failed.len(), 1, "{failed:?}");
    let entry = (failed[0].peer_address.port, failed[0].error);
    assert_eq!(entry, (first_port, TLS_ERROR));
    f.stop().await;
}
