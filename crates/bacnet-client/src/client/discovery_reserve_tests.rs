//! A client whose discovery table one station filled still finds a device
//! it asks for by its instance (#2833), however the Who-Is is sent; what
//! doesn't ask for one instance opens nothing. The rules themselves are
//! tested at the table (`discovery::reserve`).

use bacnet_encoding::apdu::{ComplexAck, UnconfirmedRequest, decode_apdu};
use bacnet_encoding::npdu::{Npdu, decode_npdu, encode_npdu};
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::who_has::{WhoHasObject, WhoHasRequest};
use bacnet_services::who_is::{DeviceInstanceRange, IAmRequest, WhoIsRequest};
use bacnet_test_support::{bounded, spin_until};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SentFrame, TestTransport, TestTransportHandle};
use bacnet_types::constructed::BACnetAddress;
use bacnet_types::enums::{ObjectType, PropertyIdentifier, Segmentation};
use bacnet_types::primitives::ObjectIdentifier;

use super::*;
use crate::discovery::now;

/// The device looked for, and its station.
pub(super) const N: u32 = 1_001;
pub(super) const DEVICE: [u8; 1] = [3];
/// The station that fills the table, as a router to network 7.
pub(super) const HOSTILE: [u8; 1] = [9];

fn unconfirmed(service_choice: UnconfirmedServiceChoice, data: &[u8]) -> Apdu {
    Apdu::UnconfirmedRequest(UnconfirmedRequest {
        service_choice,
        service_request: Bytes::copy_from_slice(data),
    })
}

pub(super) fn i_am(instance: u32) -> Apdu {
    i_am_taking(instance, 1476)
}

/// [`i_am`], claiming `max_apdu_length`.
pub(super) fn i_am_taking(instance: u32, max_apdu_length: u32) -> Apdu {
    let mut data = BytesMut::new();
    IAmRequest {
        object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap(),
        max_apdu_length,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 42,
    }
    .encode(&mut data);
    unconfirmed(UnconfirmedServiceChoice::I_AM, &data)
}

/// `apdu` as the client's link takes it in from station `from`, relayed
/// from `routed` when that is set.
pub(super) fn frame(from: &[u8], routed: Option<(u16, &[u8])>, apdu: &Apdu) -> ReceivedNpdu {
    let mut payload = BytesMut::new();
    encode_apdu(&mut payload, apdu).unwrap();
    let npdu = Npdu {
        source: routed.map(|(network, mac)| NpduAddress {
            network,
            mac_address: MacAddr::from_slice(mac),
        }),
        payload: payload.freeze(),
        ..Npdu::default()
    };
    let mut bytes = BytesMut::new();
    encode_npdu(&mut bytes, &npdu).unwrap();
    ReceivedNpdu::unverified(
        bytes.freeze(),
        MacAddr::from_slice(from),
        true,
        Vec::new(),
        None,
    )
}

/// The device N at [`DEVICE`]: it answers a Who-Is that names it, and a
/// read of any property with an Unsigned 7. Another station's frame gets
/// nothing.
fn answer(sent: &SentFrame) -> Option<ReceivedNpdu> {
    let reply = match decode_apdu(decode_npdu(sent.npdu.clone()).unwrap().payload).unwrap() {
        Apdu::UnconfirmedRequest(request)
            if request.service_choice == UnconfirmedServiceChoice::WHO_IS =>
        {
            let asked = WhoIsRequest::decode(&request.service_request).ok()?;
            asked
                .range
                .is_none_or(|range| range.contains(N))
                .then(|| i_am(N))?
        }
        Apdu::ConfirmedRequest(request) if sent.mac.as_slice() == DEVICE => {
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
            Apdu::ComplexAck(ComplexAck {
                segmented: false,
                more_follows: false,
                invoke_id: request.invoke_id,
                sequence_number: None,
                proposed_window_size: None,
                service_choice: request.service_choice,
                service_ack: data.freeze(),
            })
        }
        _ => return None,
    };
    Some(frame(&DEVICE, None, &reply))
}

pub(super) struct Site {
    pub(super) client: BACnetClient<TestTransport>,
    pub(super) inbound: mpsc::Sender<ReceivedNpdu>,
    pub(super) handle: TestTransportHandle,
}

/// A client on a link where N answers before the send of the question
/// returns, its discovery table filled by [`HOSTILE`]'s I-Ams.
pub(super) async fn site() -> Site {
    site_with(ClientOptions::default()).await
}

/// [`site`], its client started with `options`.
pub(super) async fn site_with(options: ClientOptions) -> Site {
    let (inbound, receiver) = mpsc::channel(64);
    let replies = inbound.clone();
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(receiver)
        .on_send(move |sent| {
            let replies = replies.clone();
            async move {
                if let Some(reply) = answer(&sent) {
                    replies.send(reply).await.unwrap();
                    // The dispatch task takes it in before the send ends.
                    for _ in 0..100 {
                        tokio::task::yield_now().await;
                    }
                }
                Ok(())
            }
        });
    let handle = transport.handle();
    let config = ClientConfig::default();
    let client = BACnetClient::start_with_options(config, transport.build(), options)
        .await
        .unwrap();
    for n in 0..4_096u32 {
        let there = n.to_be_bytes();
        let announced = frame(&HOSTILE, Some((7, &there)), &i_am(100_000 + n));
        inbound.send(announced).await.unwrap();
    }
    spin_until("the table is full", async || client.device_table_full()).await;
    Site {
        client,
        inbound,
        handle,
    }
}

pub(super) fn only(instance: u32) -> Option<DeviceInstanceRange> {
    Some(DeviceInstanceRange::single(instance).unwrap())
}

/// One station fills the table with 4,096 rows. A Who-Is for every device,
/// or for a range, finds no new one; a Who-Is for the instance alone does,
/// though the answer comes before the send returns, and the device is read
/// by its instance.
#[tokio::test(start_paused = true)]
async fn a_device_asked_for_by_its_instance_is_found_in_a_full_table() {
    let site = site().await;
    let client = &site.client;
    let mut events = client.device_events();
    let around = DeviceInstanceRange::new(N - 1, N + 1).unwrap();
    for range in [None, Some(around)] {
        client.who_is(Broadcast::Local, range).await.unwrap();
        assert!(client.get_device(N).await.unwrap().is_none(), "{range:?}");
    }
    assert!(events.try_recv().is_err(), "a dropped I-Am tells no one");

    client.who_is(Broadcast::Local, only(N)).await.unwrap();
    let event = events.try_recv().expect("the device is announced");
    assert_eq!(event.kind, DeviceEventKind::Discovered);
    assert_eq!(event.device.object_identifier.instance_number(), N);
    let station = client.resolve_device(N).await.unwrap();
    let object = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1).unwrap();
    let ack = client
        .read_property(&station, object, PropertyIdentifier::PRESENT_VALUE, None)
        .await
        .unwrap();
    assert_eq!(ack.property_value, [0x21, 7]);

    // It still counts as full, for every device nobody asked for.
    assert!(client.device_table_full());
    let stranger = frame(&[4], None, &i_am(N + 1));
    site.inbound.send(stranger).await.unwrap();
    let known = frame(&DEVICE, None, &i_am(N));
    site.inbound.send(known).await.unwrap();
    let event = bounded(events.recv()).await.unwrap();
    assert_eq!(event.kind, DeviceEventKind::Updated, "the frame after it");
    assert!(client.get_device(N + 1).await.unwrap().is_none());
    assert_eq!(client.discovered_devices().await.len(), 4_097);
}

/// Every way to send a Who-Is for one instance keeps room for the answers:
/// each scope, one station on this link and behind a router, and the same
/// as raw octets.
#[tokio::test(start_paused = true)]
async fn every_form_of_who_is_for_one_instance_keeps_room() {
    let Site { client, .. } = site().await;
    let choice = UnconfirmedServiceChoice::WHO_IS;
    let raw = |instance| {
        let mut data = BytesMut::new();
        let range = only(instance);
        WhoIsRequest { range }.encode(&mut data);
        data
    };
    let remote = BACnetAddress {
        network_number: 5,
        mac_address: MacAddr::from_slice(&[8]),
    };
    let since = now();
    let noted = |instance| !client.device_table_full_for(instance, since);
    let mut asked = 2_000;
    let mut next = || {
        asked += 1;
        assert!(!noted(asked));
        asked
    };

    for scope in [Broadcast::Local, Broadcast::Network(5), Broadcast::Global] {
        let instance = next();
        client.who_is(scope, only(instance)).await.unwrap();
        assert!(noted(instance), "{scope:?}");
    }
    let instance = next();
    client
        .who_is_directed(&DEVICE, only(instance))
        .await
        .unwrap();
    assert!(noted(instance), "one station here");
    let instance = next();
    client
        .who_is_directed(&remote, only(instance))
        .await
        .unwrap();
    assert!(noted(instance), "one station behind a router");
    let instance = next();
    client
        .unconfirmed_request(&DEVICE, choice, &raw(instance))
        .await
        .unwrap();
    assert!(noted(instance), "octets to one station here");
    let instance = next();
    client
        .unconfirmed_request(&remote, choice, &raw(instance))
        .await
        .unwrap();
    assert!(noted(instance), "octets to one station behind a router");
    let instance = next();
    client
        .broadcast_unconfirmed(choice, &raw(instance))
        .await
        .unwrap();
    assert!(noted(instance), "octets to this network");
    let instance = next();
    client
        .broadcast_network_unconfirmed(choice, &raw(instance), 5)
        .await
        .unwrap();
    assert!(noted(instance), "octets to one network");
    let instance = next();
    client
        .broadcast_global_unconfirmed(choice, &raw(instance))
        .await
        .unwrap();
    assert!(noted(instance), "octets to every network");
}

/// What doesn't ask for one instance keeps no room: a Who-Is for a range or
/// with octets that aren't a Who-Is's, a Who-Has naming one device, whose
/// answer is no I-Am, and a Who-Is refused before anything is sent.
#[tokio::test(start_paused = true)]
async fn what_asks_for_no_one_instance_keeps_no_room() {
    let Site { client, .. } = site().await;
    let since = now();
    let noted = |instance| !client.device_table_full_for(instance, since);
    let choice = UnconfirmedServiceChoice::WHO_IS;
    let mut octets = BytesMut::new();
    let range = only(N);
    WhoIsRequest { range }.encode(&mut octets);

    let range = DeviceInstanceRange::new(N, N + 1).unwrap();
    client.who_is(Broadcast::Local, Some(range)).await.unwrap();
    client.who_is(Broadcast::Local, None).await.unwrap();
    let cut = &octets[..octets.len() - 1];
    client.broadcast_unconfirmed(choice, cut).await.unwrap();
    let object = WhoHasObject::Name("AI-1".to_string());
    client
        .who_has(Broadcast::Local, object.clone(), only(N))
        .await
        .unwrap();
    let mut who_has = BytesMut::new();
    let range = only(N);
    WhoHasRequest { range, object }
        .encode(&mut who_has)
        .unwrap();
    client
        .broadcast_unconfirmed(UnconfirmedServiceChoice::WHO_HAS, &who_has)
        .await
        .unwrap();
    // The same octets as another service's.
    client
        .broadcast_unconfirmed(UnconfirmedServiceChoice::WHO_HAS, &octets)
        .await
        .unwrap();
    assert!(!noted(N));

    for network in [0, 0xFFFF] {
        client
            .who_is(Broadcast::Network(network), only(N))
            .await
            .unwrap_err();
        client
            .broadcast_network_unconfirmed(choice, &octets, network)
            .await
            .unwrap_err();
    }
    let nowhere: [u8; 0] = [];
    client.who_is_directed(&nowhere, only(N)).await.unwrap_err();
    client.device_table.asking.restrict(true);
    client
        .who_is(Broadcast::Local, only(N))
        .await
        .expect_err("the node may not initiate");
    client.device_table.asking.restrict(false);
    assert!(!noted(N));
    client.who_is(Broadcast::Local, only(N)).await.unwrap();
    assert!(noted(N));
}

/// A client with its table full, by hand, whose first Who-Is waits for its
/// question for the network's number to go out (#2572).
pub(super) async fn asking_first() -> (
    BACnetClient<TestTransport>,
    TestTransportHandle,
    mpsc::Sender<ReceivedNpdu>,
) {
    let (inbound, receiver) = mpsc::channel(1);
    let transport = TestTransport::builder()
        .local_mac(&[1])
        .inbound(receiver)
        .number_controls();
    let handle = transport.handle();
    let client = BACnetClient::start(ClientConfig::default(), transport.build())
        .await
        .unwrap();
    for n in 0..4_096u32 {
        client
            .add_device(100_000 + n, &n.to_be_bytes())
            .await
            .unwrap();
    }
    (client, handle, inbound)
}

/// The 30 seconds start with the Who-Is, not with the question for the
/// network's number that goes ahead of it, however long that one takes
/// (#3157).
#[tokio::test(start_paused = true)]
async fn a_note_starts_once_the_number_question_is_out() {
    let (client, handle, _inbound) = asking_first().await;
    let since = now();
    let noted = || !client.device_table_full_for(N, since);
    handle.block_next_send();
    let slow = async {
        bounded(handle.wait_blocked()).await;
        tokio::time::advance(Duration::from_secs(20)).await;
        assert!(!noted(), "the Who-Is hasn't gone");
        handle.release_sends(1);
    };
    let (sent, ()) = tokio::join!(client.who_is(Broadcast::Local, only(N)), slow);
    sent.unwrap();
    assert_eq!(handle.sent().len(), 2, "the question and the Who-Is");
    tokio::time::advance(Duration::from_secs(29)).await;
    assert!(noted(), "49 seconds after the question");
    tokio::time::advance(Duration::from_secs(1)).await;
    assert!(!noted());
}

/// A node that restricts initiation while the question for the network's
/// number goes out refuses the Who-Is after it (#2617), and nothing is noted.
#[tokio::test(start_paused = true)]
async fn a_who_is_refused_after_the_number_question_notes_nothing() {
    let (client, handle, _inbound) = asking_first().await;
    let since = now();
    handle.block_next_send();
    let restrict = async {
        bounded(handle.wait_blocked()).await;
        client.device_table.asking.restrict(true);
        handle.release_sends(1);
    };
    let (sent, ()) = tokio::join!(client.who_is(Broadcast::Local, only(N)), restrict);
    sent.expect_err("the node may not initiate");
    assert!(client.device_table_full_for(N, since));
}

/// A send that fails leaves the note: the frame may have reached some
/// stations, and an answer is one all the same. Like any note it ends by
/// its time.
#[tokio::test(start_paused = true)]
async fn a_who_is_whose_send_failed_stays_noted_for_its_time() {
    let Site {
        client,
        inbound,
        handle,
    } = site().await;
    let mut events = client.device_events();
    let since = now();
    handle.fail_next_send();
    client
        .who_is(Broadcast::Local, only(2_000))
        .await
        .unwrap_err();
    assert!(!client.device_table_full_for(2_000, since));
    let late = frame(&DEVICE, None, &i_am(2_000));
    inbound.send(late).await.unwrap();
    let event = bounded(events.recv()).await.unwrap();
    assert_eq!(event.device.object_identifier.instance_number(), 2_000);
    tokio::time::advance(Duration::from_secs(30)).await;
    assert!(client.device_table_full_for(2_000, since));
}
