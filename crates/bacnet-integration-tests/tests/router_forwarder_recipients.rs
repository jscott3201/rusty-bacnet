//! Notifications sent to the router alone, and which recipients name a
//! broadcast on the arrival network or a station of it (#3379, Clause
//! 12.51).

use bacnet_encoding::apdu::Apdu;
use bacnet_server::server::{BACnetServer, DeviceBinding};
use bacnet_services::who_is::IAmRequest;
use bacnet_types::constructed::BACnetRecipient;
use bacnet_types::enums::{ConfirmedServiceChoice, Segmentation, UnconfirmedServiceChoice};
use bytes::BytesMut;

use crate::router_application_node::{device, event_notification};
use crate::router_forwarder::*;

/// A device on network 10, and its station there.
const BOUND: u32 = 910;
const AT: u8 = 9;

/// Sent to the router alone, a confirmed notification from network 10 goes
/// to a station on either network and by broadcast to 20, not by broadcast
/// to 10. With port 1 disabled it goes nowhere. The Simple-ACK comes every
/// time.
#[tokio::test(start_paused = true)]
async fn a_confirmed_notification_goes_to_stations_on_its_own_network_too() {
    let recipients = [
        everyone_on(10),
        address(10, &[AT]),
        everyone_on(20),
        address(20, &[AT]),
    ];
    let service = ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION;
    for start in BOTH {
        for (filter, taken) in [
            (None, true),
            (Some([(1, true), (2, false)]), true),
            (Some([(1, false), (2, true)]), false),
        ] {
            let mut forwarder = forwarder(&recipients);
            forwarder.set_port_filter(filter.map(|filter| ports(&filter)));
            let site = Site::start(start, forwarder).await;
            let request = event_notification(3).into();
            let (answer, copies) = site.ask(10, service, request).await;
            assert!(matches!(answer, Apdu::SimpleAck(_)), "{answer:?}");
            let mut expected = vec![
                copied(1, 10, &[AT]),
                copied(2, 20, &[]),
                copied(3, 20, &[AT]),
            ];
            expected.retain(|_| taken);
            assert_eq!(copies, expected, "{start:?} {filter:?}");
            assert_eq!(site.not_forwarded(), u64::from(!taken));
            site.stop().await;
        }
    }
}

/// Station 0xFF on the arrival network is every station there, whether an
/// address or a Device binding names it, so even a notification sent to the
/// router alone isn't sent there; on the other network it is. A binding
/// marked one station names one, and gets its copy.
#[tokio::test(start_paused = true)]
async fn a_station_in_a_broadcast_form_is_a_broadcast_there() {
    let bound = |instance| BACnetRecipient::Device(device(instance));
    let recipients = [
        address(10, &[0xFF]),
        address(20, &[0xFF]),
        bound(BOUND),
        bound(BOUND + 1),
    ];
    let binding = |instance| DeviceBinding::routed(device(instance), 10, [0xFF], [ROUTER]).unwrap();
    for start in BOTH {
        let server = BACnetServer::generic_builder()
            .device_binding(binding(BOUND))
            .unwrap()
            .device_binding(binding(BOUND + 1).one_station())
            .unwrap();
        let site = Site::start_with(start, forwarder(&recipients), server).await;
        site.on(10).put(&notification(), SENDER, false, None).await;
        let copies = site.copies().await;
        assert_eq!(
            copies
                .iter()
                .map(|copy| (copy.process, copy.on))
                .collect::<Vec<_>>(),
            [(FIRST + 1, 20), (FIRST + 3, 10)],
            "{start:?}"
        );
        // From network 20 the first two change places, and the bound ones
        // are on another network.
        site.on(20).put(&notification(), SENDER, false, None).await;
        let copies = site.copies().await;
        assert_eq!(
            copies
                .iter()
                .map(|copy| (copy.process, copy.on))
                .collect::<Vec<_>>(),
            [(FIRST, 10), (FIRST + 2, 10), (FIRST + 3, 10)],
            "{start:?}"
        );
        site.stop().await;
    }
}

/// A recipient given as a Device is judged by where its binding puts it, a
/// configured binding as one learned from an I-Am: on the arrival network
/// it gets a notification sent to the router alone, and not one heard there
/// by broadcast. One heard on the other network it gets either way.
#[tokio::test(start_paused = true)]
async fn a_device_bound_on_the_arrival_network_is_a_station_there() {
    let recipients = [BACnetRecipient::Device(device(BOUND)), everyone_on(20)];
    for start in BOTH {
        for configured in [true, false] {
            let mut server = BACnetServer::generic_builder();
            if configured {
                let binding = DeviceBinding::routed(device(BOUND), 10, [AT], [ROUTER]);
                server = server.device_binding(binding.unwrap()).unwrap();
            }
            let site = Site::start_with(start, forwarder(&recipients), server).await;
            let network = site.on(10);
            if !configured {
                // The first copy waits for the I-Am its Who-Is asks for.
                network.put(&notification(), SENDER, false, None).await;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                network.put(&i_am(), AT, true, None).await;
                site.settle().await;
                for network in NETWORKS {
                    site.on(network).sent();
                }
            }
            let there = copied(0, 10, &[AT]);
            let case = format!("{start:?}, configured {configured}");

            network.put(&notification(), SENDER, true, None).await;
            assert_eq!(site.copies().await, [copied(1, 20, &[])], "{case}");
            network.put(&notification(), SENDER, false, None).await;
            assert_eq!(
                site.copies().await,
                [there.clone(), copied(1, 20, &[])],
                "{case}"
            );
            site.on(20).put(&notification(), SENDER, true, None).await;
            assert_eq!(site.copies().await, [there], "{case}");
            site.stop().await;
        }
    }
}

/// The I-Am of device [`BOUND`].
fn i_am() -> Apdu {
    let mut parameters = BytesMut::new();
    IAmRequest {
        object_identifier: device(BOUND),
        max_apdu_length: 480,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 0,
    }
    .encode(&mut parameters);
    Apdu::UnconfirmedRequest(bacnet_encoding::apdu::UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::I_AM,
        service_request: parameters.freeze(),
    })
}
