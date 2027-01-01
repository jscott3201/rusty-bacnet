//! Port_Filter on a router (#3379, Clause 12.51.11, Table 12-58 footnote
//! 1): what a start fills in, what it refuses, and which port's
//! notifications a forwarder takes.

use bacnet_encoding::apdu::Apdu;
use bacnet_encoding::constructed::{decode_port_permission, encode_port_permission};
use bacnet_endpoint::Node;
use bacnet_endpoint::link::Prebuilt;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::notification_forwarder::NotificationForwarderObject;
use bacnet_server::server::BACnetServer;
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::constructed::BACnetPortPermission;
use bacnet_types::enums::{ConfirmedServiceChoice, ErrorCode, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;
use tokio::sync::mpsc::{Sender, channel};
use tokio::time::{Duration, sleep};

use crate::router_application_node::hosted;
use crate::router_forwarder::*;

const PORT_FILTER: PropertyIdentifier = PropertyIdentifier::PORT_FILTER;

/// Port_Filter as the forwarder in `database` serves it; `None` without the
/// property.
fn served(database: &ObjectDatabase) -> Option<Vec<BACnetPortPermission>> {
    let forwarder = database.get(&forwarder_id()).unwrap();
    let Ok(PropertyValue::List(elements)) = forwarder.read_property(PORT_FILTER, None) else {
        return None;
    };
    let decoded = elements.iter().map(|element| {
        let PropertyValue::ApplicationData(octets) = element else {
            panic!("{element:?}");
        };
        decode_port_permission(octets, 0).unwrap().0
    });
    Some(decoded.collect())
}

/// Which of the two networks a notification heard there is forwarded from,
/// to the other one.
async fn forwarded_from(site: &Site) -> [bool; 2] {
    let mut from = [false; 2];
    for (taken, (network, copies)) in from
        .iter_mut()
        .zip([(10, [copied(1, 20, &[])]), (20, [copied(0, 10, &[])])])
    {
        let link = site.on(network);
        link.put(&notification(), SENDER, true, None).await;
        let sent = site.copies().await;
        *taken = !sent.is_empty();
        assert!(sent.is_empty() || sent == copies, "{sent:?}");
    }
    from
}

/// A forwarder with a copy for each network, and `filter`.
fn filtered(filter: Option<&[(u8, bool)]>) -> NotificationForwarderObject {
    let mut forwarder = forwarder(&[everyone_on(10), everyone_on(20)]);
    forwarder.set_port_filter(filter.map(ports));
    forwarder
}

/// Write `entries` to Port_Filter, or to its element `index`, from network
/// 10: `Ok`, or the error code the write is refused with.
async fn write(site: &Site, index: Option<u32>, entries: &[(u8, bool)]) -> Result<(), ErrorCode> {
    let mut value = BytesMut::new();
    for permission in ports(entries) {
        encode_port_permission(&mut value, &permission);
    }
    write_octets(site, index, value.to_vec()).await
}

async fn write_octets(
    site: &Site,
    index: Option<u32>,
    property_value: Vec<u8>,
) -> Result<(), ErrorCode> {
    let request = WritePropertyRequest {
        object_identifier: forwarder_id(),
        property_identifier: PORT_FILTER,
        property_array_index: index,
        property_value,
        priority: None,
    };
    let mut parameters = BytesMut::new();
    request.encode(&mut parameters).unwrap();
    let service = ConfirmedServiceChoice::WRITE_PROPERTY;
    let (answer, copies) = site.ask(10, service, parameters.freeze()).await;
    assert_eq!(copies, []);
    match answer {
        Apdu::SimpleAck(_) => Ok(()),
        Apdu::Error(error) => Err(error.error_code),
        other => panic!("{other:?}"),
    }
}

/// Left out, Port_Filter names each of the router's ports, enabled, once the
/// server has started; a list the application gives in another order is kept
/// as it is.
#[tokio::test(start_paused = true)]
async fn a_start_fills_port_filter_in_and_keeps_a_list_in_another_order() {
    let reversed: &[(u8, bool)] = &[(2, true), (1, false)];
    for start in BOTH {
        for (given, expected, from) in [
            (None, &[(1, true), (2, true)][..], [true, true]),
            (Some(reversed), reversed, [false, true]),
        ] {
            let site = Site::start(start, filtered(given)).await;
            let now = served(&*database(&site.host).await);
            assert_eq!(now, Some(ports(expected)), "{start:?}");
            assert_eq!(forwarded_from(&site).await, from, "{start:?} {given:?}");
            site.stop().await;
        }
    }
}

/// A list that isn't the router's ports refuses the start, naming the
/// forwarder and the ports, and hands the database back as it was: the
/// forwarder beside it, whose list is left out, still has none.
#[tokio::test(start_paused = true)]
async fn a_list_that_is_not_the_routers_ports_refuses_the_start() {
    let refused: [&[(u8, bool)]; 7] = [
        &[],
        &[(0, true)],
        &[(2, true)],
        &[(1, true), (2, true), (3, true)],
        &[(0, true), (1, true), (2, true)],
        &[(1, true), (1, true)],
        &[(1, true), (2, true), (2, false)],
    ];
    for start in BOTH {
        for given in refused {
            let mut wrong = NotificationForwarderObject::new(2, "Wrong").unwrap();
            wrong.set_port_filter(Some(ports(given)));
            let (mut routing, port) = routing().await;
            let server = BACnetServer::generic_builder();
            let started = host(start, port, vec![filtered(None), wrong], server).await;
            let Err(refusal) = started else {
                panic!("{start:?} took {given:?}");
            };
            let (error, database) = refusal.into_parts();
            assert!(matches!(error, Error::InvalidConfig(_)), "{error:?}");
            let text = error.to_string();
            for named in ["Notification Forwarder 2", "Port_Filter", "1 to 2"] {
                assert!(text.contains(named), "{text}");
            }
            let database = database.expect("the database comes back");
            assert_eq!(served(&database), None, "{start:?} {given:?}");
            routing.router.stop().await.unwrap();
        }
    }
}

/// The ports as configured at the start: a notification is taken from the
/// enabled port alone, and one heard on the other counts as not forwarded.
#[tokio::test(start_paused = true)]
async fn a_disabled_port_forwards_nothing_it_hears() {
    for start in BOTH {
        for enabled in [[true, false], [false, true], [true, true], [false, false]] {
            let filter = [(1, enabled[0]), (2, enabled[1])];
            let site = Site::start(start, filtered(Some(&filter))).await;
            assert_eq!(forwarded_from(&site).await, enabled, "{start:?}");
            let off = enabled.iter().filter(|enabled| !**enabled).count();
            assert_eq!(site.not_forwarded(), off as u64, "{start:?} {enabled:?}");
            site.stop().await;
        }
    }
}

/// A node makes the check before its link starts, so the refusal leaves it
/// ready to start, with its database and the router's port.
#[tokio::test(start_paused = true)]
async fn a_node_checks_the_list_before_its_link_starts() {
    let (_routing, port) = routing().await;
    let (identity, mut database) = hosted(100, 1476);
    let wrong = filtered(Some(&[(0, true)]));
    database.add(Box::new(wrong)).unwrap();
    let node = Node::builder(Prebuilt::new(port)).device(identity);
    let node = node
        .database(database)
        .server(BACnetServer::generic_builder());
    let mut node = node.build().await.unwrap();
    let refusal = node.start().await.unwrap_err();
    let (error, database) = refusal.into_parts();
    assert!(matches!(error, Error::InvalidConfig(_)), "{error:?}");
    assert!(database.is_none(), "the node keeps it");
    assert!(node.can_start());
}

/// Written over the network, Port_Filter decides from then on: one element,
/// or the whole array. A list that names other ports, in another number or
/// order, is refused with VALUE_OUT_OF_RANGE and changes nothing, since a
/// write can't change the size or the Port IDs; the size itself is
/// WRITE_ACCESS_DENIED.
#[tokio::test(start_paused = true)]
async fn forwarding_follows_a_written_port_filter() {
    for start in BOTH {
        let site = Site::start(start, filtered(None)).await;
        assert_eq!(forwarded_from(&site).await, [true, true]);
        assert_eq!(write(&site, Some(2), &[(2, false)]).await, Ok(()));
        assert_eq!(forwarded_from(&site).await, [true, false], "{start:?}");
        let whole = [(1, false), (2, true)];
        assert_eq!(write(&site, None, &whole).await, Ok(()));
        assert_eq!(forwarded_from(&site).await, [false, true], "{start:?}");

        let others: [&[(u8, bool)]; 5] = [
            &[(0, true)],
            &[(1, true)],
            &[(2, true), (1, true)],
            &[(0, true), (1, true)],
            &[(1, true), (2, true), (3, true)],
        ];
        for other in others {
            let refused = Err(ErrorCode::VALUE_OUT_OF_RANGE);
            assert_eq!(write(&site, None, other).await, refused, "{other:?}");
        }
        assert_eq!(
            write(&site, Some(1), &[(3, true)]).await,
            Err(ErrorCode::VALUE_OUT_OF_RANGE)
        );
        assert_eq!(
            write_octets(&site, Some(0), vec![0x21, 1]).await,
            Err(ErrorCode::WRITE_ACCESS_DENIED)
        );
        let now = served(&*database(&site.host).await);
        assert_eq!(now, Some(ports(&whole)), "{start:?}");
        assert_eq!(forwarded_from(&site).await, [false, true], "{start:?}");
        site.stop().await;
    }
}

/// A forwarder added while the server runs, without Port_Filter, has none
/// and takes from every port.
#[tokio::test(start_paused = true)]
async fn a_forwarder_added_later_takes_from_every_port() {
    let mut later = NotificationForwarderObject::new(FORWARDER, "Later").unwrap();
    for (network, process) in [10, 20].into_iter().zip(FIRST..) {
        let destination = destination(everyone_on(network), process, false);
        later.add_destination(destination).unwrap();
    }
    let first = NotificationForwarderObject::new(2, "First");
    let site = Site::start(Start::Node, first.unwrap()).await;
    let shared = site.host.server().database();
    shared.write().await.add(Box::new(later)).unwrap();
    assert_eq!(served(&*database(&site.host).await), None);
    assert_eq!(forwarded_from(&site).await, [true, true]);
    site.stop().await;
}

/// A device that doesn't route starts with any Port_Filter and keeps it:
/// left out, the property is absent, and its one port is Port ID 0.
#[tokio::test(start_paused = true)]
async fn a_device_that_does_not_route_receives_through_port_0() {
    type Given = Option<&'static [(u8, bool)]>;
    let cases: [(Given, usize); 4] = [
        (None, 1),
        (Some(&[(0, true)]), 1),
        (Some(&[(0, false)]), 0),
        (Some(&[(1, true)]), 0),
    ];
    for (given, copies) in cases {
        let mut forwarder = forwarder(&[address(0, &[9]), address(20, &[9])]);
        forwarder.set_port_filter(given.map(ports));
        let (inbound, rx): (Sender<ReceivedNpdu>, _) = channel(4);
        let link = TestTransport::builder().local_mac(&[ROUTER]).inbound(rx);
        let link = link.build();
        let log = link.sent();
        let (identity, mut database) = hosted(100, 1476);
        database.add(Box::new(forwarder)).unwrap();
        let server = BACnetServer::generic_builder().device(identity);
        let server = server.database(database).transport(link).build().await;
        let mut server = server.unwrap();
        assert_eq!(served(&*server.database().read().await), given.map(ports));
        sleep(Duration::from_secs(1)).await;
        log.clear();
        put(&inbound, &notification(), SENDER, false, None).await;
        sleep(Duration::from_secs(60)).await;
        let heard = log.take();
        let to_9 = heard.iter().filter(|frame| {
            let npdu = frame.decode_npdu();
            !npdu.is_network_message() && npdu.destination.is_none() && frame.mac[..] == [9]
        });
        assert_eq!(to_9.count(), copies, "{given:?}: {heard:?}");
        server.stop().await.unwrap();
    }
}
