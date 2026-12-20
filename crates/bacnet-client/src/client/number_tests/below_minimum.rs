//! An I-Am whose Max APDU Length Accepted is below 50 octets (#3159), in
//! the forms that come through a router. One relayed back from this
//! network lands on a local row by the number alone, and leaves another
//! device's row with a usable value as it was. One that names a routed
//! row through another station than its router is held by the route
//! check, whatever value it claims, before the Max APDU rule is reached.
//! Each is counted.
use super::asking::open_site;
use super::local_routes::{
    PEER, REMOTE_NETWORK, ROUTER, THIS_NETWORK, relayed_from, send_to_client,
};
use crate::client::BACnetClient;
use crate::discovery::RoutedDeviceConfig;
use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest};
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{ObjectType, Segmentation, UnconfirmedServiceChoice};
use bacnet_types::primitives::ObjectIdentifier;
use bytes::BytesMut;
use tokio::time::{Duration, timeout};

/// An I-Am from Device `instance` claiming `max_apdu_length`.
fn i_am_claiming(instance: u32, max_apdu_length: u32) -> Apdu {
    let mut service_request = BytesMut::new();
    IAmRequest {
        object_identifier: ObjectIdentifier::new(ObjectType::DEVICE, instance).unwrap(),
        max_apdu_length,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 260,
    }
    .encode(&mut service_request);
    Apdu::UnconfirmedRequest(UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::I_AM,
        service_request: service_request.freeze(),
    })
}

/// Wait until the client has counted `count` below-minimum I-Ams.
async fn counted(client: &BACnetClient<TestTransport>, count: u64) {
    timeout(Duration::from_secs(1), async {
        while client.below_minimum_max_apdu_i_ams() < count {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the client counted the I-Am");
}

#[tokio::test(start_paused = true)]
async fn a_relayed_i_am_below_50_octets_leaves_another_device_s_row_as_it_is() {
    let site = open_site(true).await;
    site.taught(THIS_NETWORK, 0).await;
    let mut events = site.client.device_events();
    send_to_client(&site.inbound, &i_am_claiming(9, 1476), &PEER, None).await;
    timeout(Duration::from_secs(1), events.recv())
        .await
        .expect("device 9 found")
        .unwrap();

    // Device 10 "relayed" from this network at PEER's MAC: a local row by
    // the number alone, which PEER's usable row keeps.
    let relayed = relayed_from(THIS_NETWORK, &PEER);
    send_to_client(&site.inbound, &i_am_claiming(10, 0), &ROUTER, relayed).await;
    counted(&site.client, 1).await;
    assert!(events.try_recv().is_err(), "nothing changed");
    let row = site.client.get_device_at(0, &PEER).await.unwrap();
    assert_eq!(row.object_identifier.instance_number(), 9);
    assert_eq!(row.max_apdu_length, 1476);
    site.client.stop().await.unwrap();
}

/// Pins the count only: the route check holds this I-Am before the Max
/// APDU rule is reached, so the row reads the same without that rule.
#[tokio::test(start_paused = true)]
async fn a_held_routed_i_am_below_50_octets_is_still_counted() {
    let site = open_site(false).await;
    let station = [4];
    site.client
        .add_routed_device(RoutedDeviceConfig {
            instance: 9,
            router_mac: ROUTER.to_vec(),
            remote_network: REMOTE_NETWORK,
            remote_mac: station.to_vec(),
            max_apdu_length: 480,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            max_segments_accepted: None,
        })
        .await
        .unwrap();

    // Through station 6, not the row's router: the route check holds it.
    let routed = relayed_from(REMOTE_NETWORK, &station);
    send_to_client(&site.inbound, &i_am_claiming(9, 0), &[6], routed).await;
    counted(&site.client, 1).await;
    let row = site
        .client
        .get_device_at(REMOTE_NETWORK, &station)
        .await
        .unwrap();
    assert_eq!(row.mac_address.as_slice(), ROUTER, "the router kept");
    assert_eq!(row.max_apdu_length, 480);
    site.client.stop().await.unwrap();
}
