//! The direct connection records (#2852) over real TLS: a dial and an
//! accepted connection, each from its Connect exchange to its end, a dial
//! that fails, and a URI too long for a row.
use bacnet_types::constructed::BACnetSCDirectConnection;
use bacnet_types::enums::ScConnectionState as RowState;
use bacnet_types::sc_port::MAX_URI_OCTETS;

use super::*;

/// Wait until the records satisfy `done`, and return them.
async fn records_when(
    f: &Fixture,
    done: impl Fn(&[BACnetSCDirectConnection]) -> bool,
) -> Vec<BACnetSCDirectConnection> {
    tokio::time::timeout(WAIT, async {
        loop {
            let records = f.records.direct_connections();
            if done(&records) {
                return records;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("records stayed {:?}", f.records.direct_connections()))
}

#[tokio::test]
async fn a_dial_and_an_accepted_connection_each_have_a_record_to_their_end() {
    let mut f = Fixture::new(2).await;
    // The listener's configured cap reached the recorder: room for the
    // pool's 16, its 2 and the ended ones.
    assert_eq!(f.records.capacity(), 16 + 2 + 16);
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let records = f.records.direct_connections();
    assert_eq!(records.len(), 1);
    let dialled = &records[0];
    assert_eq!(dialled.uri, f.uri);
    assert_eq!(dialled.connection_state, RowState::CONNECTED);
    assert_eq!(dialled.peer_vmac, Some(REMOTE));
    assert_eq!(dialled.peer_uuid, Some([2; 16]));
    let reached = dialled.peer_address.as_ref().expect("a TLS dial's address");
    assert_eq!(reached.port, f.remote.local_addr().port());
    assert_eq!((dialled.error, &dialled.error_details), (None, &None));

    // A third node connects in: a record with no URI (Clause 12.56.Y22).
    let other = f.ca.node_config(vec!["client".into()]);
    let (incoming, accept) = claim(&f.local, other, THIRD, [3; 16]).await;
    assert_eq!(accept.function, ScFunction::ConnectAccept);
    let records = records_when(&f, |records| records.len() == 2).await;
    let accepted = &records[1];
    assert_eq!(accepted.uri, "");
    assert_eq!(accepted.connection_state, RowState::CONNECTED);
    assert_eq!(accepted.peer_vmac, Some(THIRD));
    assert_eq!(accepted.peer_uuid, Some([3; 16]));
    assert!(accepted.peer_address.is_some());

    // The accepted peer's socket goes without a Disconnect-Request.
    drop(incoming);
    let records = records_when(&f, |records| {
        records[1].connection_state != RowState::CONNECTED
    })
    .await;
    assert_eq!(
        records[1].connection_state,
        RowState::DISCONNECTED_WITH_ERRORS
    );
    assert!(records[1].error.is_some() && records[1].error_details.is_some());
    assert_eq!(records[0].connection_state, RowState::CONNECTED);

    // Turning dial-out off ends the dialled connection in order. Its
    // record is now the one with the latest event, so the last.
    f.stop().await;
    let records = f.records.direct_connections();
    assert_eq!(records[1].connection_state, RowState::NOT_CONNECTED);
    assert_eq!(records[1].error, None);
    assert_eq!(records[1].uri, f.uri);
    assert_eq!(records[0].uri, "");
}

/// A peer that stops says so with a Disconnect-Request, which this node
/// answers: an end in order, with no error. (A dialled connection that
/// fails is in `direct_worker_tests`.)
#[tokio::test]
async fn a_dialled_connection_the_peer_ends_in_order_has_no_error() {
    let mut f = Fixture::new(1).await;
    f.send().await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    f.remote.stop().await;
    let records = records_when(&f, |records| {
        records[0].connection_state != RowState::CONNECTED
    })
    .await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].peer_vmac, Some(REMOTE));
    assert_eq!(records[0].connection_state, RowState::NOT_CONNECTED);
    assert_eq!((records[0].error, &records[0].error_details), (None, &None));
    f.stop().await;
}

/// A dial nobody answers is a FAILED_TO_CONNECT record that names no peer;
/// the dial that then works replaces it.
#[tokio::test]
async fn a_failed_dial_has_a_record_the_next_connection_replaces() {
    let mut f = Fixture::new(1).await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let nowhere = format!(
        "wss://localhost:{}/.bacnet/sc",
        closed.local_addr().unwrap().port()
    );
    drop(closed);
    assert!(f.send_to(&nowhere).await.is_err());
    let records = f.records.direct_connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].uri, nowhere);
    assert_eq!(records[0].connection_state, RowState::FAILED_TO_CONNECT);
    assert!(records[0].error.is_some());
    assert_eq!((records[0].peer_vmac, records[0].peer_uuid), (None, None));
    assert_eq!(records[0].peer_address, None);

    f.send().await.unwrap();
    let records = f.records.direct_connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].connection_state, RowState::CONNECTED);
    assert_eq!(records[0].uri, f.uri);
    f.stop().await;
}

/// A URI longer than a row takes is still dialled, and its record shows it
/// empty.
#[tokio::test]
async fn a_uri_too_long_for_a_row_is_dialled_and_shown_empty() {
    let mut f = Fixture::new(1).await;
    let long = format!("{}?{}", f.uri, "a".repeat(MAX_URI_OCTETS));
    f.send_to(&long).await.unwrap();
    receive(&mut f.remote_rx, LOCAL).await;
    let records = f.records.direct_connections();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].uri, "");
    assert_eq!(records[0].connection_state, RowState::CONNECTED);
    assert_eq!(records[0].peer_vmac, Some(REMOTE));
    assert_eq!(f.records.blanked_uris(), 1);
    f.stop().await;
}
