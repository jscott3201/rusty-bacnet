//! An I-Am whose Max APDU Length Accepted is below the 50 octets every
//! device accepts (#3159): it doesn't replace a usable value the device's
//! row holds, it doesn't displace a row of another instance that holds one,
//! it is counted, and a device never heard with a usable value keeps
//! today's typed length error. The relayed form, and a routed one the
//! table holds, are in `number_tests::below_minimum`.

use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest, decode_apdu, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, decode_npdu, encode_npdu};
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::{ReceivedNpdu, TransportPort};
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    ConfirmedServiceChoice, ObjectType, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;
use tokio::sync::{broadcast, mpsc};
use tokio::time::{Duration, timeout};

use super::{BACnetClient, DeviceEvent};

const CLIENT_MAC: [u8; 1] = [0x01];
const DEVICE_MAC: [u8; 1] = [0x02];
const INSTANCE: u32 = 3159;
/// A routed device's network and its MAC there, behind `DEVICE_MAC`.
const REMOTE_NETWORK: u16 = 7;
const REMOTE_MAC: [u8; 1] = [0x09];

/// Long enough for a frame to cross the loopback pair; a request that is
/// sent is seen well inside it.
const PROMPT: Duration = Duration::from_secs(1);

/// A client and, at the other end of its loopback link, the device's raw
/// link: it sends the I-Ams and sees every frame the client sends, routed
/// ones included.
struct Lab {
    client: BACnetClient<LoopbackTransport>,
    device: LoopbackTransport,
    device_rx: mpsc::Receiver<ReceivedNpdu>,
    events: broadcast::Receiver<DeviceEvent>,
}

async fn lab() -> Lab {
    let (client_transport, mut device) =
        LoopbackTransport::pair(CLIENT_MAC.to_vec(), DEVICE_MAC.to_vec());
    let device_rx = device.start().await.unwrap();
    let client = BACnetClient::generic_builder()
        .transport(client_transport)
        .build()
        .await
        .unwrap();
    let events = client.device_events();
    Lab {
        client,
        device,
        device_rx,
        events,
    }
}

/// An I-Am for `instance` claiming `max_apdu_length`, sent by the device's
/// link, from `routed` when it is relayed from another network.
fn i_am(instance: u32, max_apdu_length: u32, routed: Option<(u16, &[u8])>) -> BytesMut {
    let mut service_request = BytesMut::new();
    IAmRequest {
        object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap(),
        max_apdu_length,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 42,
    }
    .encode(&mut service_request);
    let apdu = Apdu::UnconfirmedRequest(UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::I_AM,
        service_request: service_request.freeze(),
    });
    let mut apdu_buf = BytesMut::new();
    encode_apdu(&mut apdu_buf, &apdu).unwrap();
    let npdu = Npdu {
        payload: apdu_buf.freeze(),
        source: routed.map(|(network, mac)| NpduAddress {
            network,
            mac_address: MacAddr::from_slice(mac),
        }),
        ..Npdu::default()
    };
    let mut npdu_buf = BytesMut::new();
    encode_npdu(&mut npdu_buf, &npdu).unwrap();
    npdu_buf
}

impl Lab {
    /// Send an I-Am and wait until the client has taken it.
    async fn hear(&mut self, instance: u32, max_apdu_length: u32, routed: Option<(u16, &[u8])>) {
        self.device
            .send_unicast(&i_am(instance, max_apdu_length, routed), &CLIENT_MAC)
            .await
            .unwrap();
        timeout(PROMPT, self.events.recv())
            .await
            .expect("the client took the I-Am")
            .expect("device events stay open");
    }

    /// Send an I-Am the client takes without telling anyone, and wait
    /// until it has counted `count` below-minimum I-Ams.
    async fn hear_counted(&mut self, instance: u32, max_apdu_length: u32, count: u64) {
        self.device
            .send_unicast(&i_am(instance, max_apdu_length, None), &CLIENT_MAC)
            .await
            .unwrap();
        timeout(PROMPT, async {
            while self.client.below_minimum_max_apdu_i_ams() < count {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        })
        .await
        .expect("the client counted the I-Am");
    }

    /// The instance at the device's local address.
    async fn row_instance(&self) -> u32 {
        self.client
            .get_device_at(0, &DEVICE_MAC)
            .await
            .expect("the device has a row")
            .object_identifier
            .instance_number()
    }

    /// The Max APDU Length Accepted of the row at the device's address.
    async fn row_max_apdu(&self, routed: bool) -> u32 {
        let (network, mac) = if routed {
            (REMOTE_NETWORK, &REMOTE_MAC[..])
        } else {
            (0, &DEVICE_MAC[..])
        };
        self.client
            .get_device_at(network, mac)
            .await
            .expect("the device has a row")
            .max_apdu_length
    }

    /// Whether a ReadProperty to the device goes out.
    async fn request_is_sent(&mut self, routed: bool) -> Result<(), Error> {
        let to = if routed {
            super::Station::routed(&DEVICE_MAC, REMOTE_NETWORK, &REMOTE_MAC)
        } else {
            super::Station::local(&DEVICE_MAC)
        };
        let request = self.client.confirmed_request(
            &to,
            ConfirmedServiceChoice::READ_PROPERTY,
            &[0x0C, 0x02, 0x00, 0x00, 0x00, 0x08],
        );
        let device_rx = &mut self.device_rx;
        let sent = async move {
            loop {
                let frame = device_rx.recv().await.expect("the device's link is open");
                let npdu = decode_npdu(frame.npdu).unwrap();
                if matches!(decode_apdu(npdu.payload), Ok(Apdu::ConfirmedRequest(_))) {
                    return;
                }
            }
        };
        tokio::select! {
            result = request => result.map(drop),
            () = sent => Ok(()),
            _ = tokio::time::sleep(PROMPT) => panic!("the request neither went out nor failed"),
        }
    }

    async fn stop(self) {
        self.client.stop().await.unwrap();
        self.device.stop().await.unwrap();
    }
}

/// Whether nothing the client sent is a confirmed request.
fn no_request_in(device_rx: &mut mpsc::Receiver<ReceivedNpdu>) -> bool {
    while let Ok(frame) = device_rx.try_recv() {
        let npdu = decode_npdu(frame.npdu).unwrap();
        if matches!(decode_apdu(npdu.payload), Ok(Apdu::ConfirmedRequest(_))) {
            return false;
        }
    }
    true
}

#[tokio::test(start_paused = true)]
async fn an_i_am_below_50_octets_keeps_the_usable_value_of_the_device_s_row() {
    let mut lab = lab().await;
    lab.hear(INSTANCE, 1476, None).await;
    for claimed in [0, 1, 49] {
        lab.hear(INSTANCE, claimed, None).await;
        assert_eq!(
            lab.row_max_apdu(false).await,
            1476,
            "after a claim of {claimed}"
        );
    }
    assert_eq!(lab.client.below_minimum_max_apdu_i_ams(), 3);
    lab.request_is_sent(false).await.unwrap();
    lab.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_routed_i_am_below_50_octets_keeps_the_usable_value_too() {
    let mut lab = lab().await;
    let routed = Some((REMOTE_NETWORK, &REMOTE_MAC[..]));
    lab.hear(INSTANCE, 480, routed).await;
    lab.hear(INSTANCE, 0, routed).await;
    assert_eq!(lab.row_max_apdu(true).await, 480);
    assert_eq!(lab.client.below_minimum_max_apdu_i_ams(), 1);
    lab.request_is_sent(true).await.unwrap();
    lab.stop().await;
}

#[tokio::test(start_paused = true)]
async fn a_device_first_heard_below_50_octets_fails_as_before() {
    let mut lab = lab().await;
    lab.hear(INSTANCE, 49, None).await;
    assert_eq!(lab.row_max_apdu(false).await, 49);
    assert_eq!(lab.client.below_minimum_max_apdu_i_ams(), 1);
    let refused = lab.request_is_sent(false).await;
    assert!(
        matches!(&refused, Err(error @ Error::InvalidConfig(_))
            if error.to_string().contains("MinimumMessageSize")),
        "{refused:?}"
    );
    assert!(no_request_in(&mut lab.device_rx), "nothing went out");
    lab.stop().await;
}

#[tokio::test(start_paused = true)]
async fn another_usable_value_still_replaces_the_old_one() {
    let mut lab = lab().await;
    lab.hear(INSTANCE, 1476, None).await;
    lab.hear(INSTANCE, 480, None).await;
    assert_eq!(lab.row_max_apdu(false).await, 480);
    lab.hear(INSTANCE, 50, None).await;
    assert_eq!(lab.row_max_apdu(false).await, 50, "50 octets is usable");
    assert_eq!(lab.client.below_minimum_max_apdu_i_ams(), 0);
    lab.stop().await;
}

/// Another instance below 50 octets at an address whose row holds a usable
/// value changes nothing, so one such frame can't displace a working
/// device; it is counted all the same.
#[tokio::test(start_paused = true)]
async fn another_instance_below_50_octets_leaves_a_usable_row_as_it_is() {
    let mut lab = lab().await;
    lab.hear(INSTANCE, 1476, None).await;
    lab.hear_counted(INSTANCE + 1, 0, 1).await;
    assert!(lab.events.try_recv().is_err(), "nothing changed");
    assert_eq!(lab.row_instance().await, INSTANCE);
    assert_eq!(lab.row_max_apdu(false).await, 1476);
    lab.request_is_sent(false).await.unwrap();
    lab.stop().await;
}

/// A row without a usable value holds nothing to keep: another instance's
/// claim takes the address, as any I-Am does.
#[tokio::test(start_paused = true)]
async fn another_instance_takes_an_address_without_a_usable_value() {
    let mut lab = lab().await;
    lab.hear(INSTANCE, 49, None).await;
    lab.hear(INSTANCE + 1, 0, None).await;
    // The replaced device's Lost event, then the new one's Discovered.
    timeout(PROMPT, lab.events.recv()).await.unwrap().unwrap();
    assert_eq!(lab.row_instance().await, INSTANCE + 1);
    assert_eq!(lab.row_max_apdu(false).await, 0);
    assert_eq!(lab.client.below_minimum_max_apdu_i_ams(), 2);
    lab.stop().await;
}
