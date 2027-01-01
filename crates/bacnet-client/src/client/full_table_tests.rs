//! Registrations by hand, and requests by address, once the discovery table
//! holds its 4,096 rows (#3248). A registration that stored nothing says so
//! and changes nothing, where it used to return `Ok`; one for an address the
//! table holds refreshes it; a request that names its station or its router
//! needs no row.

use bacnet_encoding::apdu::{ComplexAck, decode_apdu};
use bacnet_encoding::npdu::{Npdu, decode_npdu, encode_npdu};
use bacnet_npdu::NetworkMessageType;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SentFrame, TestTransport};
use bacnet_types::enums::{ObjectType, PropertyIdentifier, Segmentation};
use bacnet_types::primitives::ObjectIdentifier;

use super::super::discovery_reserve_tests::{DEVICE, N, Site, asking_first, only, site};
use super::*;

/// The most rows without the reserve.
const FULL: usize = 4_096;
/// The router of the registrations here, and a network behind it.
const ROUTER: [u8; 1] = [9];
const FAR: u16 = 5;

/// A registration of `instance` at `mac` on `network`, behind [`ROUTER`].
fn behind(instance: u32, network: u16, mac: &[u8]) -> RoutedDeviceConfig {
    RoutedDeviceConfig {
        instance,
        router_mac: ROUTER.to_vec(),
        remote_network: network,
        remote_mac: mac.to_vec(),
        max_apdu_length: 480,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    }
}

/// Every row, to compare before and after.
async fn rows(client: &BACnetClient<TestTransport>) -> String {
    format!("{:?}", client.discovered_devices().await)
}

/// `done` says the table is full, by name and with its size.
fn assert_full(done: Result<(), Error>) {
    let error = done.expect_err("the table has no room");
    assert!(matches!(error, Error::LimitReached(_)), "{error:?}");
    let text = error.to_string();
    assert!(text.contains("the discovery table is full"), "{text}");
    assert!(text.contains("4096 addresses"), "{text}");
}

/// Neither registration finds room for a new address, and neither changes a
/// row.
#[tokio::test(start_paused = true)]
async fn a_full_table_refuses_a_new_address() {
    let Site { client, .. } = site().await;
    let before = rows(&client).await;
    assert_full(client.add_device(N, &DEVICE).await);
    assert_full(client.add_routed_device(behind(N, FAR, &[3])).await);
    assert_eq!(rows(&client).await, before);
    assert!(client.get_device(N).await.unwrap().is_none());

    // With room again, both are stored.
    client.clear_devices().await;
    client.add_device(N, &DEVICE).await.unwrap();
    client
        .add_routed_device(behind(N + 1, FAR, &[3]))
        .await
        .unwrap();
    assert_eq!(client.discovered_devices().await.len(), 2);
}

/// The rows kept for the answers to a lookup (#2833) are for I-Ams alone:
/// a registration of the instance asked for is refused too.
#[tokio::test(start_paused = true)]
async fn a_registration_takes_no_row_kept_for_a_lookup() {
    let Site { client, .. } = site().await;
    // Nobody is N + 1, so its lookup leaves four rows open to its answers.
    client.who_is(Broadcast::Local, only(N + 1)).await.unwrap();
    assert_full(client.add_device(N + 1, &DEVICE).await);
    assert_full(client.add_routed_device(behind(N + 1, FAR, &[3])).await);
    assert_eq!(client.discovered_devices().await.len(), FULL);
}

/// An address the table holds is refreshed: its capabilities, and the
/// instance at it, which leaves the number of rows as it was.
#[tokio::test(start_paused = true)]
async fn a_full_table_still_refreshes_the_addresses_it_holds() {
    let Site { client, .. } = site().await;
    let held = 7u32.to_be_bytes();
    let row = || async { client.get_device_at(7, &held).await.unwrap() };
    let was = row().await;
    assert_eq!(was.max_apdu_length, 1476);
    let instance = was.object_identifier.instance_number();
    client
        .add_routed_device(behind(instance, 7, &held))
        .await
        .unwrap();
    assert_eq!(row().await.max_apdu_length, 480);
    // Another device at the address takes the row over.
    client
        .add_routed_device(behind(N + 1, 7, &held))
        .await
        .unwrap();
    assert_eq!(row().await.object_identifier.instance_number(), N + 1);

    // A device on this network: its own lookup gave it a row.
    client.who_is(Broadcast::Local, only(N)).await.unwrap();
    let row = || async { client.get_device_at(0, &DEVICE).await.unwrap() };
    assert_eq!(row().await.vendor_id, 42, "its I-Am");
    client.add_device(N, &DEVICE).await.unwrap();
    assert_eq!(row().await.vendor_id, 0, "refreshed by hand");
    client.add_device(N + 2, &DEVICE).await.unwrap();
    assert_eq!(row().await.object_identifier.instance_number(), N + 2);
    assert_eq!(client.discovered_devices().await.len(), FULL + 1);
}

/// A routed registration naming the client's own network is a local row
/// (#1358), and hears of the full table as any other.
#[tokio::test(start_paused = true)]
async fn a_full_table_refuses_a_registration_on_the_clients_own_network() {
    let (_inbound, receiver) = mpsc::channel(1);
    let transport = TestTransport::builder().local_mac(&[1]).inbound(receiver);
    let known = NetworkNumberSource::Given(FAR);
    let client = BACnetClient::start_with_options(
        ClientConfig::default(),
        transport.build(),
        ClientOptions::default().with_network_number(known),
    )
    .await
    .unwrap();
    for n in 0..FULL as u32 {
        client.add_device(n, &n.to_be_bytes()).await.unwrap();
    }
    assert_eq!(client.network_number(), Some(FAR), "the premise");
    assert_full(client.add_routed_device(behind(N, FAR, &DEVICE)).await);
    assert!(client.get_device_at(0, &DEVICE).await.is_none());
    // The local row it names is refreshed.
    let held = 7u32.to_be_bytes();
    client
        .add_routed_device(behind(7, FAR, &held))
        .await
        .unwrap();
    let row = client.get_device_at(0, &held).await.unwrap();
    assert_eq!(row.max_apdu_length, 480);
    assert_eq!(client.discovered_devices().await.len(), FULL);
}

/// A routed registration that is stored has the client ask for its
/// network's number (#2572). One that isn't stored leaves nothing the
/// answer could fold, and asks nothing.
#[tokio::test(start_paused = true)]
async fn a_refused_routed_registration_asks_for_no_number() {
    let (client, handle, _inbound) = asking_first().await;
    assert_full(client.add_routed_device(behind(N, FAR, &[3])).await);
    assert!(handle.sent().is_empty(), "nothing is sent");
    client.clear_devices().await;
    client
        .add_routed_device(behind(N, FAR, &[3]))
        .await
        .unwrap();
    let frames = handle.sent().frames();
    assert_eq!(frames.len(), 1);
    assert_eq!(
        frames[0].decode_npdu().message_type,
        Some(NetworkMessageType::WHAT_IS_NETWORK_NUMBER)
    );
}

/// Answers a read of any property with an Unsigned 7, as the station the
/// request names: on this link, or behind the router it went to.
fn answer(sent: &SentFrame) -> Option<ReceivedNpdu> {
    let asked = decode_npdu(sent.npdu.clone()).unwrap();
    let Apdu::ConfirmedRequest(request) = decode_apdu(asked.payload).unwrap() else {
        return None;
    };
    let read = ReadPropertyRequest::decode(&request.service_request).unwrap();
    let mut data = BytesMut::new();
    ReadPropertyACK {
        object_identifier: read.object_identifier,
        property_identifier: read.property_identifier,
        property_array_index: None,
        property_value: vec![0x21, 7],
    }
    .encode(&mut data)
    .unwrap();
    let mut payload = BytesMut::new();
    let ack = Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id: request.invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: request.service_choice,
        service_ack: data.freeze(),
    });
    encode_apdu(&mut payload, &ack).unwrap();
    let npdu = Npdu {
        source: asked.destination,
        payload: payload.freeze(),
        ..Npdu::default()
    };
    let mut bytes = BytesMut::new();
    encode_npdu(&mut bytes, &npdu).unwrap();
    Some(ReceivedNpdu::unverified(
        bytes.freeze(),
        sent.mac.clone(),
        false,
        Vec::new(),
        None,
    ))
}

/// A request that names a station on this link, or a station and its
/// router, goes and is answered with no row for it; one that leaves the
/// router to the table finds no route, and says so before it sends.
#[tokio::test(start_paused = true)]
async fn a_request_by_address_needs_no_row_unless_the_row_is_its_route() {
    let (inbound, receiver) = mpsc::channel(16);
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(receiver)
        .on_send(move |sent| {
            let replies = inbound.clone();
            async move {
                if let Some(reply) = answer(&sent) {
                    replies.send(reply).await.unwrap();
                }
                Ok(())
            }
        });
    let client = BACnetClient::start(ClientConfig::default(), transport.build())
        .await
        .unwrap();
    for n in 0..FULL as u32 {
        client.add_device(n, &n.to_be_bytes()).await.unwrap();
    }
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let read = async |station: &Station| {
        client
            .read_property(station, object, PropertyIdentifier::PRESENT_VALUE, None)
            .await
            .map(|ack| ack.property_value)
    };
    let here = Station::local(&DEVICE);
    assert_eq!(read(&here).await.unwrap(), [0x21, 7]);
    let routed = Station::routed(&ROUTER, FAR, &[3]);
    assert_eq!(read(&routed).await.unwrap(), [0x21, 7]);
    let refused = read(&Station::remote(FAR, &[3])).await.unwrap_err();
    assert!(matches!(refused, Error::UnknownDevice { .. }), "{refused}");
    assert_eq!(client.discovered_devices().await.len(), FULL);
}
