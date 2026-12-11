//! The direct listener's failed connection requests (#2852) over real TLS:
//! a Connect-Request it refuses, and a flood of connections that never get
//! through the TLS handshake.
use bacnet_types::constructed::{BACnetSCFailedConnectionRequest, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::ScConnectionState as RowState;
use tokio::io::AsyncWriteExt;

use super::*;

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
    let bad = || async {
        let mut tcp = crate::port_ownership::connect_loopback(address).await;
        let port = tcp.local_addr().unwrap().port();
        // Not a ClientHello.
        let _ = tcp.write_all(b"GET / HTTP/1.1\r\n\r\n").await;
        port
    };
    let mut last = 0;
    for _ in 0..200 {
        last = bad().await;
    }
    // A connection of the flood may have been turned away at a cap;
    // whatever each met, they share one entry.
    let of = |port| {
        move |failed: &[BACnetSCFailedConnectionRequest]| {
            failed
                .last()
                .is_some_and(|entry| entry.peer_address.port == port)
        }
    };
    let failed = failed_when(&f, of(last)).await;
    assert_eq!(failed.len(), 1, "{failed:?}");
    // One more, alone, once the flood's handshakes are over: it is not
    // turned away, and fails as what it is. While any of the flood's
    // still holds a pending slot it may be, so it is sent until it is not.
    let tls_error = (ErrorClass::COMMUNICATION, ErrorCode::TLS_ERROR);
    let failed = tokio::time::timeout(WAIT, async {
        loop {
            let port = bad().await;
            let failed = failed_when(&f, of(port)).await;
            if failed[0].error == tls_error {
                return failed;
            }
        }
    })
    .await
    .expect("a lone bad handshake fails as a TLS error");
    assert_eq!(failed.len(), 1, "{failed:?}");
    assert_eq!((failed[0].peer_vmac, failed[0].peer_uuid), (None, None));
    assert!(f.records.direct_connections().is_empty());

    let other = f.ca.node_config(vec!["client".into()]);
    let (_third, accept) = claim(&f.local, other, THIRD, [3; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    assert_eq!(f.records.failed_requests().len(), 1);
    f.stop().await;
}
