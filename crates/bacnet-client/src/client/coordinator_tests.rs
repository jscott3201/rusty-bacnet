use crate::client::Station;
use std::collections::HashSet;
use std::sync::Arc;

use bacnet_encoding::apdu::{self, Apdu};
use bacnet_encoding::npdu::decode_npdu;
use bacnet_endpoint_core::coordinator::CanonicalPeer;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::TransportPort;
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use bytes::Bytes;
use tokio::task::JoinHandle;
use tokio::time::{Duration, timeout};

use super::{BACnetClient, ClientConfig};

const CLIENT_MAC: &[u8] = &[1];
const ROUTER_MAC: &[u8] = &[2];

async fn receive_invoke_id(
    receiver: &mut tokio::sync::mpsc::Receiver<bacnet_transport::port::ReceivedNpdu>,
) -> u8 {
    let received = timeout(Duration::from_secs(2), receiver.recv())
        .await
        .expect("request send timed out")
        .expect("request channel closed");
    let npdu = decode_npdu(received.npdu).expect("valid request NPDU");
    match apdu::decode_apdu(npdu.payload).expect("valid request APDU") {
        Apdu::ConfirmedRequest(request) => request.invoke_id,
        other => panic!("expected ConfirmedRequest, got {other:?}"),
    }
}

async fn wait_for_active_count(client: &BACnetClient<LoopbackTransport>, expected: usize) {
    timeout(Duration::from_secs(2), async {
        loop {
            if client.tsm.lock().coordinated_active_count() == expected {
                return;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("coordinator active count did not reach {expected}"));
}

async fn seed_pending_transaction(client: &BACnetClient<LoopbackTransport>) {
    client
        .tsm
        .lock()
        .register_coordinated_transaction_with_progress(
            MacAddr::from_slice(ROUTER_MAC),
            CanonicalPeer::direct(ROUTER_MAC),
            ConfirmedServiceChoice::READ_PROPERTY,
            false,
        )
        .unwrap();
}

#[tokio::test]
async fn client_stop_releases_coordinated_pending_transactions() {
    let (client_transport, _peer_transport) =
        LoopbackTransport::pair(CLIENT_MAC.to_vec(), ROUTER_MAC.to_vec());
    let client = BACnetClient::start(ClientConfig::default(), client_transport)
        .await
        .unwrap();
    seed_pending_transaction(&client).await;
    assert_eq!(client.tsm.lock().coordinated_active_count(), 1);

    client.stop().await.unwrap();
    assert_eq!(client.tsm.lock().coordinated_active_count(), 0);
}

#[tokio::test]
async fn client_drop_releases_coordinated_pending_transactions() {
    let (client_transport, _peer_transport) =
        LoopbackTransport::pair(CLIENT_MAC.to_vec(), ROUTER_MAC.to_vec());
    let client = BACnetClient::start(ClientConfig::default(), client_transport)
        .await
        .unwrap();
    seed_pending_transaction(&client).await;
    let tsm = Arc::clone(&client.tsm);
    assert_eq!(tsm.lock().coordinated_active_count(), 1);

    drop(client);
    assert_eq!(tsm.lock().coordinated_active_count(), 0);
}

#[tokio::test]
async fn initial_send_failure_cancels_the_exact_coordinated_lease() {
    let (client_transport, peer_transport) =
        LoopbackTransport::pair(CLIENT_MAC.to_vec(), ROUTER_MAC.to_vec());
    drop(peer_transport);
    let client = BACnetClient::start(ClientConfig::default(), client_transport)
        .await
        .unwrap();

    assert!(
        client
            .confirmed_request(ROUTER_MAC, ConfirmedServiceChoice::READ_PROPERTY, &[0x0C],)
            .await
            .is_err()
    );
    assert_eq!(client.tsm.lock().pending_count(), 0);
    assert_eq!(client.tsm.lock().coordinated_active_count(), 0);

    client.stop().await.unwrap();
}

#[tokio::test]
async fn client_uses_one_global_generation_safe_pool_across_direct_and_routed_peers() {
    let (client_transport, mut peer_transport) =
        LoopbackTransport::pair(CLIENT_MAC.to_vec(), ROUTER_MAC.to_vec());
    let mut peer_rx = peer_transport.start().await.unwrap();
    let client = Arc::new(
        BACnetClient::start(
            ClientConfig {
                requests: crate::client::RequestSettings::new()
                    .with_apdu_timeout(Duration::from_secs(60))
                    .with_apdu_retries(0),
                ..ClientConfig::default()
            },
            client_transport,
        )
        .await
        .unwrap(),
    );
    let mut requests: Vec<JoinHandle<Result<Bytes, Error>>> = Vec::new();
    let mut invoke_ids = HashSet::new();

    for index in 0..256u16 {
        let request_client = Arc::clone(&client);
        let request = if index % 2 == 0 {
            // The first goes to the peer itself, which answers it below.
            let destination = match index {
                0 => ROUTER_MAC.to_vec(),
                _ => index.to_be_bytes().to_vec(),
            };
            tokio::spawn(async move {
                request_client
                    .confirmed_request(&destination, ConfirmedServiceChoice::READ_PROPERTY, &[0x0C])
                    .await
            })
        } else {
            // Two octets are LonTalk's: a first octet of 0x00 would be a
            // broadcast there, which no confirmed request goes to (#2709).
            let destination = (0x0100 | index).to_be_bytes().to_vec();
            tokio::spawn(async move {
                request_client
                    .confirmed_request(
                        &Station::routed(ROUTER_MAC, index, &destination),
                        ConfirmedServiceChoice::READ_PROPERTY,
                        &[0x0C],
                    )
                    .await
            })
        };
        let invoke_id = receive_invoke_id(&mut peer_rx).await;
        assert!(invoke_ids.insert(invoke_id));
        requests.push(request);
    }
    assert_eq!(invoke_ids.len(), 256);
    wait_for_active_count(&client, 256).await;

    let exhausted = timeout(
        Duration::from_secs(1),
        client.confirmed_request(&[0xFF], ConfirmedServiceChoice::READ_PROPERTY, &[0x0C]),
    )
    .await
    .expect("exhaustion did not return synchronously");
    assert!(matches!(
        exhausted,
        Err(Error::LimitReached(message))
            if message.to_string() == "invoke IDs exhausted: none free in the client's share of the pool"
    ));
    assert!(
        timeout(Duration::from_millis(50), peer_rx.recv())
            .await
            .is_err()
    );

    // An answer gives its invoke ID back at once, and the next request, to
    // another device, takes it: one pool for every device. A request
    // dropped by its caller would hold it for an APDU timeout (#3037).
    let released_invoke_id = 0;
    let mut reject = bytes::BytesMut::new();
    apdu::encode_apdu(
        &mut reject,
        &Apdu::Reject(apdu::RejectPdu {
            invoke_id: released_invoke_id,
            reject_reason: bacnet_types::enums::RejectReason::OTHER,
        }),
    )
    .unwrap();
    let mut answer = bytes::BytesMut::new();
    bacnet_encoding::npdu::encode_npdu(
        &mut answer,
        &bacnet_encoding::npdu::Npdu {
            payload: reject.freeze(),
            ..Default::default()
        },
    )
    .unwrap();
    peer_transport
        .send_unicast(&answer, CLIENT_MAC)
        .await
        .unwrap();
    let first = requests.remove(0);
    assert!(first.await.unwrap().is_err(), "rejected");
    wait_for_active_count(&client, 255).await;

    let replacement_client = Arc::clone(&client);
    let replacement = tokio::spawn(async move {
        replacement_client
            .confirmed_request(&[0, 0], ConfirmedServiceChoice::READ_PROPERTY, &[0x0D])
            .await
    });
    assert_eq!(receive_invoke_id(&mut peer_rx).await, released_invoke_id);
    wait_for_active_count(&client, 256).await;

    // Dropped by their callers, the rest end at once and keep their
    // invoke IDs for the hold.
    replacement.abort();
    let _ = replacement.await;
    for request in requests {
        request.abort();
        let _ = request.await;
    }
    timeout(Duration::from_secs(2), async {
        while client.tsm.lock().pending_count() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("every transaction ends");
    assert_eq!(client.tsm.lock().coordinated_active_count(), 256);
    // One APDU timeout on, every hold has ended. The clock is paused only
    // here, so the waits above run on real time.
    tokio::time::pause();
    tokio::time::sleep(client.apdu_timeout()).await;
    timeout(Duration::from_secs(1), async {
        while client.tsm.lock().coordinated_active_count() != 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("every held invoke ID is given back");

    let client = Arc::try_unwrap(client).unwrap_or_else(|_| panic!("client still shared"));
    client.stop().await.unwrap();
    peer_transport.stop().await.unwrap();
}
