//! [`BACnetClient::check_request_size`] (#2852): a request's own checks
//! before its first frame, asked with nothing sent.

use std::time::Instant;

use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, Segmentation};
use bacnet_types::error::{Error, SegmentationError};
use bacnet_types::primitives::ObjectIdentifier;

use crate::client::{BACnetClient, Station};
use crate::discovery::DiscoveredDevice;

/// The peer's MAC, here or behind the router.
const PEER: [u8; 1] = [2];
/// The router to network [`NETWORK`].
const ROUTER: [u8; 1] = [9];
const NETWORK: u16 = 5;

async fn client(segmentation: Segmentation) -> (BACnetClient<TestTransport>, SendLog) {
    let transport = TestTransport::builder().local_mac(&[1]).build();
    let sent = transport.sent();
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .segmentation(segmentation)
        .build()
        .await
        .unwrap();
    (client, sent)
}

/// A row for the peer as its I-Am would leave it: on this link, or behind
/// [`ROUTER`] on [`NETWORK`] when `routed`.
fn peer(
    max_apdu_length: u32,
    segmentation_supported: Segmentation,
    max_segments_accepted: Option<u32>,
    routed: bool,
) -> DiscoveredDevice {
    DiscoveredDevice {
        object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, 1201).unwrap(),
        mac_address: MacAddr::from_slice(if routed { &ROUTER } else { &PEER }),
        max_apdu_length,
        segmentation_supported,
        max_segments_accepted,
        vendor_id: 42,
        last_seen: Instant::now(),
        last_announced: None,
        source_network: routed.then_some(NETWORK),
        source_address: routed.then(|| MacAddr::from_slice(&PEER)),
    }
}

fn refused_as(result: Result<(), Error>) -> SegmentationError {
    match result {
        Err(Error::Segmentation(refusal)) => refusal,
        other => panic!("expected a segmentation refusal, got {other:?}"),
    }
}

#[tokio::test(start_paused = true)]
async fn a_request_that_fits_one_apdu_passes_whatever_the_peer_segments() {
    let (client, sent) = client(Segmentation::SEGMENTED_BOTH).await;
    let row = peer(128, Segmentation::NO_SEGMENTATION, None, false);
    client.device_table.lock().upsert(row);

    assert!(client.check_request_size(&PEER, &[0; 124]).is_ok());
    let refusal = refused_as(client.check_request_size(&PEER, &[0; 125]));
    assert!(
        matches!(refusal, SegmentationError::PeerCannotReceive { .. }),
        "{refusal:?}"
    );
    assert!(sent.is_empty(), "a check sends nothing");
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_takes_segments_takes_as_many_as_it_says() {
    let (client, sent) = client(Segmentation::SEGMENTED_BOTH).await;
    // 122 octets of service data in each segment of a 128-octet APDU.
    let row = peer(128, Segmentation::SEGMENTED_BOTH, Some(2), false);
    client.device_table.lock().upsert(row);

    assert!(client.check_request_size(&PEER, &[0; 244]).is_ok());
    let refusal = refused_as(client.check_request_size(&PEER, &[0; 245]));
    assert!(
        matches!(
            refusal,
            SegmentationError::PeerSegmentLimit {
                segments: 3,
                max: 2
            }
        ),
        "{refusal:?}"
    );
    assert!(sent.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_client_that_sends_no_segments_refuses_a_request_that_needs_them() {
    let (client, sent) = client(Segmentation::SEGMENTED_RECEIVE).await;
    client
        .device_table
        .lock()
        .upsert(peer(128, Segmentation::SEGMENTED_BOTH, None, false));

    assert!(client.check_request_size(&PEER, &[0; 124]).is_ok());
    let refusal = refused_as(client.check_request_size(&PEER, &[0; 125]));
    assert!(
        matches!(refusal, SegmentationError::LocalCannotTransmit),
        "{refusal:?}"
    );
    assert!(sent.is_empty());
}

/// A routed path's limit sizes the check as it sizes the request: the
/// default of 228 octets until one is configured, whatever the peer takes,
/// and the check and the request itself say the same.
#[tokio::test(start_paused = true)]
async fn a_routed_path_sizes_the_check_as_it_sizes_the_request() {
    let (client, sent) = client(Segmentation::SEGMENTED_BOTH).await;
    let row = peer(1476, Segmentation::NO_SEGMENTATION, None, true);
    client.device_table.lock().upsert(row);
    let station = Station::remote(NETWORK, &PEER);
    let data = [0; 400];

    let refusal = refused_as(client.check_request_size(&station, &data));
    assert!(
        matches!(refusal, SegmentationError::PeerCannotReceive { .. }),
        "{refusal:?}"
    );
    let sent_anyway = client
        .confirmed_request(&station, ConfirmedServiceChoice::WRITE_PROPERTY, &data)
        .await;
    assert!(
        matches!(
            sent_anyway,
            Err(Error::Segmentation(
                SegmentationError::PeerCannotReceive { .. }
            ))
        ),
        "the request is refused as the check said: {sent_anyway:?}"
    );

    client
        .configure_routed_path_max_npdu(&ROUTER, NETWORK, 1497)
        .unwrap();
    assert!(client.check_request_size(&station, &data).is_ok());
    let through = Station::routed(&ROUTER, NETWORK, &PEER);
    assert!(client.check_request_size(&through, &data).is_ok());
    assert!(sent.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_remote_station_with_no_route_is_refused() {
    let (client, sent) = client(Segmentation::SEGMENTED_BOTH).await;
    let result = client.check_request_size(&Station::remote(NETWORK, &PEER), &[0; 8]);
    assert!(
        matches!(result, Err(Error::UnknownDevice { .. })),
        "{result:?}"
    );
    assert!(sent.is_empty());
}
