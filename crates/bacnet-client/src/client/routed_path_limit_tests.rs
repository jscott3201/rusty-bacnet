use crate::client::Station;
use std::sync::Arc;

use bacnet_encoding::apdu::{self, Apdu, SegmentAck, SimpleAck, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, decode_npdu, encode_npdu};
use bacnet_npdu::{NetworkMessageType, RejectMessageReason};
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::{Duration, sleep, timeout};

use super::{BACnetClient, ClientConfig, routed_path_limits::MAX_ROUTED_PATH_ENTRIES};

pub(super) const DNET: u16 = 100;

pub(super) struct SentFrame {
    pub(super) npdu: Bytes,
    pub(super) destination: MacAddr,
}

/// A link with `max_apdu` as its egress limit, fed by the returned sender,
/// whose every send (either kind) comes out of the returned receiver.
///
/// The receiver holds every frame, retransmissions included. A test that runs
/// the client on a short APDU timeout (40 or 100 ms) runs on paused time:
/// there the timers move only when every task is idle, so a stalled runner
/// cannot expire one before the scripted reply lands. On the wall clock a
/// stall past 40 ms let the client resend a segment, as it should, and the
/// test read that copy as its next request.
pub(super) fn harness(
    local_mac: &[u8],
    max_apdu: u16,
) -> (
    TestTransport,
    mpsc::Sender<ReceivedNpdu>,
    mpsc::UnboundedReceiver<SentFrame>,
) {
    let (inbound_tx, inbound_rx) = mpsc::channel(64);
    let (outbound_tx, outbound_rx) = mpsc::unbounded_channel();
    (
        TestTransport::builder()
            .local_mac(local_mac)
            .inbound(inbound_rx)
            .egress_limit(max_apdu)
            .on_send(move |frame| {
                let sent = outbound_tx
                    .send(SentFrame {
                        npdu: frame.npdu,
                        destination: frame.mac,
                    })
                    .map_err(|_| {
                        Error::Transport(std::io::Error::other("capture observer closed"))
                    });
                async move { sent }
            })
            .build(),
        inbound_tx,
        outbound_rx,
    )
}

pub(super) fn routed_request(
    client: Arc<BACnetClient<TestTransport>>,
    router: Vec<u8>,
    dnet: u16,
    dadr: Vec<u8>,
    service_data: Vec<u8>,
) -> JoinHandle<Result<Bytes, Error>> {
    tokio::spawn(async move {
        client
            .confirmed_request(
                &Station::routed(&router, dnet, &dadr),
                ConfirmedServiceChoice::WRITE_PROPERTY,
                &service_data,
            )
            .await
    })
}

pub(super) fn confirmed_request(
    frame: SentFrame,
    expected_router: &[u8],
) -> apdu::ConfirmedRequest {
    assert_eq!(frame.destination.as_slice(), expected_router);
    let npdu = decode_npdu(frame.npdu).unwrap();
    let Apdu::ConfirmedRequest(request) = apdu::decode_apdu(npdu.payload).unwrap() else {
        panic!("expected ConfirmedRequest")
    };
    request
}

pub(super) async fn inject_apdu(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    immediate_source: &[u8],
    routed_source: Option<(u16, &[u8])>,
    apdu: Apdu,
) {
    let mut octets = BytesMut::new();
    encode_apdu(&mut octets, &apdu).unwrap();
    inject_octets(inbound, immediate_source, routed_source, octets.freeze()).await;
}

/// [`inject_apdu`] with the APDU's `octets`, which may be ones the encoder
/// refuses.
pub(super) async fn inject_octets(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    immediate_source: &[u8],
    routed_source: Option<(u16, &[u8])>,
    octets: Bytes,
) {
    let mut npdu_buf = BytesMut::new();
    encode_npdu(
        &mut npdu_buf,
        &Npdu {
            source: routed_source.map(|(network, mac)| NpduAddress {
                network,
                mac_address: MacAddr::from_slice(mac),
            }),
            payload: octets,
            ..Npdu::default()
        },
    )
    .unwrap();
    inbound
        .send(ReceivedNpdu {
            direct_response: None,
            npdu: npdu_buf.freeze(),
            source_mac: MacAddr::from_slice(immediate_source),
            link_layer_group: false,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        })
        .await
        .unwrap();
}

pub(super) async fn inject_control(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    immediate_source: &[u8],
    message_type: NetworkMessageType,
    payload: &[u8],
) {
    let mut npdu_buf = BytesMut::new();
    encode_npdu(
        &mut npdu_buf,
        &Npdu {
            message_type: Some(message_type),
            payload: Bytes::copy_from_slice(payload),
            ..Npdu::default()
        },
    )
    .unwrap();
    inbound
        .send(ReceivedNpdu {
            direct_response: None,
            npdu: npdu_buf.freeze(),
            source_mac: MacAddr::from_slice(immediate_source),
            link_layer_group: false,
            data_attributes: Vec::new(),
            provenance: TransportProvenance::unverified(),
            reply_tx: None,
        })
        .await
        .unwrap();
}

pub(super) async fn inject_reason_4(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    immediate_source: &[u8],
    dnet: u16,
) {
    inject_control(
        inbound,
        immediate_source,
        NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
        &[
            RejectMessageReason::MESSAGE_TOO_LONG.to_raw(),
            (dnet >> 8) as u8,
            dnet as u8,
        ],
    )
    .await;
}

pub(super) async fn inject_simple_ack(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    router: &[u8],
    dnet: u16,
    dadr: &[u8],
    invoke_id: u8,
) {
    inject_apdu(
        inbound,
        router,
        Some((dnet, dadr)),
        Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
        }),
    )
    .await;
}

pub(super) async fn finish_segmented(
    inbound: &mpsc::Sender<ReceivedNpdu>,
    outbound: &mut mpsc::UnboundedReceiver<SentFrame>,
    router: &[u8],
    dnet: u16,
    dadr: &[u8],
    first: apdu::ConfirmedRequest,
    max_apdu: u16,
) {
    let mut request = first;
    loop {
        assert!(request.segmented);
        assert!(6 + request.service_request.len() <= usize::from(max_apdu));
        let seq = request.sequence_number.unwrap();
        inject_apdu(
            inbound,
            router,
            Some((dnet, dadr)),
            Apdu::SegmentAck(SegmentAck {
                negative_ack: false,
                sent_by_server: true,
                invoke_id: request.invoke_id,
                sequence_number: seq,
                actual_window_size: 1,
            }),
        )
        .await;
        if !request.more_follows {
            inject_simple_ack(inbound, router, dnet, dadr, request.invoke_id).await;
            return;
        }
        request = confirmed_request(
            timeout(Duration::from_secs(1), outbound.recv())
                .await
                .unwrap()
                .unwrap(),
            router,
        );
    }
}

#[tokio::test]
async fn routed_sizing_uses_conservative_and_configured_forwarded_envelopes() {
    let local = vec![1, 2, 3, 4, 5, 6];
    let router = vec![11, 12, 13, 14, 15, 16];
    let dadr = vec![21, 22, 23, 24, 25, 26];
    let (transport, inbound, mut outbound) = harness(&local, 1490);
    let client = Arc::new(
        BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(1000)
            .build()
            .await
            .unwrap(),
    );

    // 228 NPDU - (9 + 6-byte DADR + 6-byte forwarded source) = 207 APDU.
    let first_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x55; 204],
    );
    let first = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(first.segmented);
    finish_segmented(&inbound, &mut outbound, &router, DNET, &dadr, first, 207).await;
    assert!(first_task.await.unwrap().unwrap().is_empty());

    client
        .configure_routed_path_max_npdu(&router, DNET, 1497)
        .unwrap();
    let configured_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x66; 1472],
    );
    let configured = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(!configured.segmented);
    assert_eq!(4 + configured.service_request.len(), 1476);
    inject_simple_ack(&inbound, &router, DNET, &dadr, configured.invoke_id).await;
    assert!(configured_task.await.unwrap().unwrap().is_empty());

    let client = Arc::try_unwrap(client).ok().unwrap();
    client.stop().await.unwrap();
}

#[tokio::test]
async fn subminimum_path_cap_fails_before_registration_or_emission() {
    let router = vec![2; 6];
    let dadr = vec![3; 6];
    let (transport, _inbound, mut outbound) = harness(&[1; 6], 1490);
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .build()
        .await
        .unwrap();
    client
        .configure_routed_path_max_npdu(&router, DNET, 70)
        .unwrap();

    let result = client
        .confirmed_request(
            &Station::routed(&router, DNET, &dadr),
            ConfirmedServiceChoice::READ_PROPERTY,
            &[0x0c],
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::RoutedPathTooLong { dnet: DNET })
    ));
    assert!(outbound.try_recv().is_err());
    assert_eq!(client.tsm.lock().pending_count(), 0);
    assert_eq!(client.tsm.lock().coordinated_active_count(), 0);
    client.stop().await.unwrap();
}

#[tokio::test]
async fn configured_capacity_exhaustion_fails_before_registration_or_emission() {
    let (transport, _inbound, mut outbound) = harness(&[1; 6], 1490);
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .build()
        .await
        .unwrap();

    for path in 1..=MAX_ROUTED_PATH_ENTRIES {
        let path = u16::try_from(path).unwrap();
        client
            .configure_routed_path_max_npdu(&path.to_be_bytes(), path, 1497)
            .unwrap();
    }

    let result = client
        .confirmed_request(
            &Station::routed(
                &[0xff, 0xfe],
                u16::try_from(MAX_ROUTED_PATH_ENTRIES + 1).unwrap(),
                &[3],
            ),
            ConfirmedServiceChoice::READ_PROPERTY,
            &[0x0c],
        )
        .await;
    assert!(matches!(
        result,
        Err(Error::RoutedPathCapacityExceeded {
            capacity: MAX_ROUTED_PATH_ENTRIES
        })
    ));
    assert!(outbound.try_recv().is_err());
    assert_eq!(client.tsm.lock().pending_count(), 0);
    assert_eq!(client.tsm.lock().coordinated_active_count(), 0);
    client.stop().await.unwrap();
}

// Paused time: see `harness`.
#[tokio::test(start_paused = true)]
async fn reason_4_completes_exact_caller_learns_bound_and_does_not_retry() {
    let router = vec![2];
    let dadr = vec![3];
    let (transport, inbound, mut outbound) = harness(&[1], 1486);
    let client = Arc::new(
        BACnetClient::start(
            ClientConfig {
                requests: crate::client::RequestSettings::new()
                    .with_apdu_timeout(Duration::from_millis(40))
                    .with_apdu_retries(3),
                ..ClientConfig::default()
            },
            transport,
        )
        .await
        .unwrap(),
    );
    client
        .configure_routed_path_max_npdu(&router, DNET, 1497)
        .unwrap();

    let rejected_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x44; 300],
    );
    let rejected = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(!rejected.segmented);
    assert_eq!(4 + rejected.service_request.len(), 304);
    inject_reason_4(&inbound, &router, DNET).await;
    assert!(matches!(
        timeout(Duration::from_millis(100), rejected_task)
            .await
            .unwrap()
            .unwrap(),
        Err(Error::RoutedPathTooLong { dnet: DNET })
    ));
    assert!(
        timeout(Duration::from_millis(150), outbound.recv())
            .await
            .is_err()
    );

    // The rejected 315-octet forwarded NPDU is an exclusive upper bound,
    // leaving 303 APDU octets for the next request.
    let learned_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x45; 300],
    );
    let learned = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(learned.segmented);
    finish_segmented(&inbound, &mut outbound, &router, DNET, &dadr, learned, 303).await;
    assert!(learned_task.await.unwrap().unwrap().is_empty());

    // An explicit override deliberately resets learned negative evidence.
    client
        .configure_routed_path_max_npdu(&router, DNET, 1497)
        .unwrap();
    let reset_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x46; 300],
    );
    let reset = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(!reset.segmented);
    inject_simple_ack(&inbound, &router, DNET, &dadr, reset.invoke_id).await;
    assert!(reset_task.await.unwrap().unwrap().is_empty());

    let client = Arc::try_unwrap(client).ok().unwrap();
    client.stop().await.unwrap();
}

#[tokio::test]
async fn unmatched_controls_and_direct_requests_do_not_change_path_policy() {
    let router = vec![2];
    let wrong_router = vec![9];
    let dadr = vec![3];
    let (transport, inbound, mut outbound) = harness(&[1], 1486);
    let client = Arc::new(
        BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(1000)
            .build()
            .await
            .unwrap(),
    );
    client
        .configure_routed_path_max_npdu(&router, DNET, 1497)
        .unwrap();

    let task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x31; 300],
    );
    let request = confirmed_request(outbound.recv().await.unwrap(), &router);
    inject_reason_4(&inbound, &wrong_router, DNET).await;
    inject_reason_4(&inbound, &router, DNET + 1).await;
    inject_control(
        &inbound,
        &router,
        NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
        &[RejectMessageReason::ROUTER_BUSY.to_raw(), 0, DNET as u8],
    )
    .await;
    inject_control(
        &inbound,
        &router,
        NetworkMessageType::REJECT_MESSAGE_TO_NETWORK,
        &[RejectMessageReason::MESSAGE_TOO_LONG.to_raw(), 0],
    )
    .await;
    inject_control(
        &inbound,
        &router,
        NetworkMessageType::ROUTER_BUSY_TO_NETWORK,
        &[
            RejectMessageReason::MESSAGE_TOO_LONG.to_raw(),
            0,
            DNET as u8,
        ],
    )
    .await;
    sleep(Duration::from_millis(25)).await;
    assert!(!task.is_finished());
    inject_simple_ack(&inbound, &router, DNET, &dadr, request.invoke_id).await;
    assert!(task.await.unwrap().unwrap().is_empty());

    // A stale matching control with no active path has no effect either.
    inject_reason_4(&inbound, &router, DNET).await;
    sleep(Duration::from_millis(25)).await;
    let next_task = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x32; 300],
    );
    let next = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(!next.segmented, "unmatched controls must not learn a bound");
    inject_simple_ack(&inbound, &router, DNET, &dadr, next.invoke_id).await;
    assert!(next_task.await.unwrap().unwrap().is_empty());

    let direct_mac = vec![7];
    let direct_client = Arc::clone(&client);
    let direct_target = direct_mac.clone();
    let direct_task = tokio::spawn(async move {
        direct_client
            .confirmed_request(
                &direct_target,
                ConfirmedServiceChoice::WRITE_PROPERTY,
                &[0x0c],
            )
            .await
    });
    let direct = confirmed_request(outbound.recv().await.unwrap(), &direct_mac);
    inject_reason_4(&inbound, &router, DNET).await;
    sleep(Duration::from_millis(25)).await;
    assert!(!direct_task.is_finished());
    inject_apdu(
        &inbound,
        &direct_mac,
        None,
        Apdu::SimpleAck(SimpleAck {
            invoke_id: direct.invoke_id,
            service_choice: ConfirmedServiceChoice::WRITE_PROPERTY,
        }),
    )
    .await;
    assert!(direct_task.await.unwrap().unwrap().is_empty());

    let client = Arc::try_unwrap(client).ok().unwrap();
    client.stop().await.unwrap();
}

#[tokio::test]
async fn same_path_serializes_while_a_second_router_remains_concurrent() {
    let router_a = vec![2];
    let router_b = vec![8];
    let dadr_a = vec![3];
    let dadr_b = vec![4];
    let (transport, inbound, mut outbound) = harness(&[1], 1486);
    let client = Arc::new(
        BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(1000)
            .build()
            .await
            .unwrap(),
    );

    let first_task = routed_request(
        Arc::clone(&client),
        router_a.clone(),
        DNET,
        dadr_a.clone(),
        vec![1],
    );
    let first = confirmed_request(outbound.recv().await.unwrap(), &router_a);
    let blocked_task = routed_request(
        Arc::clone(&client),
        router_a.clone(),
        DNET,
        dadr_b.clone(),
        vec![2],
    );
    let concurrent_task = routed_request(
        Arc::clone(&client),
        router_b.clone(),
        DNET,
        dadr_b.clone(),
        vec![3],
    );

    let concurrent = confirmed_request(
        timeout(Duration::from_millis(100), outbound.recv())
            .await
            .expect("different router path should remain concurrent")
            .unwrap(),
        &router_b,
    );
    assert!(!blocked_task.is_finished());
    inject_simple_ack(&inbound, &router_b, DNET, &dadr_b, concurrent.invoke_id).await;
    assert!(concurrent_task.await.unwrap().unwrap().is_empty());

    inject_simple_ack(&inbound, &router_a, DNET, &dadr_a, first.invoke_id).await;
    assert!(first_task.await.unwrap().unwrap().is_empty());
    let blocked = confirmed_request(
        timeout(Duration::from_millis(100), outbound.recv())
            .await
            .expect("same-path waiter did not resume")
            .unwrap(),
        &router_a,
    );
    inject_simple_ack(&inbound, &router_a, DNET, &dadr_b, blocked.invoke_id).await;
    assert!(blocked_task.await.unwrap().unwrap().is_empty());

    let client = Arc::try_unwrap(client).ok().unwrap();
    client.stop().await.unwrap();
}

// Paused time: see `harness`.
#[tokio::test(start_paused = true)]
async fn a_cancelled_requests_reason_4_before_the_next_send_teaches_nothing() {
    let router = vec![2];
    let dadr = vec![3];
    let (transport, inbound, mut outbound) = harness(&[1], 1486);
    let client = Arc::new(
        BACnetClient::start(
            ClientConfig {
                requests: crate::client::RequestSettings::new()
                    .with_apdu_timeout(Duration::from_millis(100))
                    .with_apdu_retries(0),
                ..ClientConfig::default()
            },
            transport,
        )
        .await
        .unwrap(),
    );
    client
        .configure_routed_path_max_npdu(&router, DNET, 1497)
        .unwrap();

    let cancelled = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x61; 300],
    );
    let _cancelled_request = confirmed_request(outbound.recv().await.unwrap(), &router);
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());

    // This control belongs to the cancelled generation. It reaches network
    // ingress before the next request is made, and must be drained without
    // completing or teaching the next generation.
    inject_reason_4(&inbound, &router, DNET).await;
    sleep(Duration::from_millis(1)).await;

    let started = tokio::time::Instant::now();
    let next = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x62; 300],
    );
    let next_request = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert_eq!(started.elapsed(), Duration::ZERO, "nothing held it up");
    assert!(
        !next_request.segmented,
        "delayed reason-4 must not poison the next generation"
    );
    inject_simple_ack(&inbound, &router, DNET, &dadr, next_request.invoke_id).await;
    assert!(next.await.unwrap().unwrap().is_empty());

    let proof = routed_request(
        Arc::clone(&client),
        router.clone(),
        DNET,
        dadr.clone(),
        vec![0x63; 300],
    );
    let proof_request = confirmed_request(outbound.recv().await.unwrap(), &router);
    assert!(
        !proof_request.segmented,
        "stale control changed learned policy"
    );
    inject_simple_ack(&inbound, &router, DNET, &dadr, proof_request.invoke_id).await;
    assert!(proof.await.unwrap().unwrap().is_empty());

    assert_eq!(client.tsm.lock().pending_count(), 0);
    let client = Arc::try_unwrap(client).ok().unwrap();
    client.stop().await.unwrap();
}

#[path = "routed_path_segment_capacity_tests.rs"]
mod segment_capacity;

#[path = "routed_path_mac_bound_tests.rs"]
mod mac_bound;

#[path = "routed_path_dnet_bound_tests.rs"]
mod dnet_bound;
