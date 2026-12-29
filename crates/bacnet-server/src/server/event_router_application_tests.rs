//! A server on a router's application port (#2601): an unconfirmed event
//! notification to a local-broadcast recipient goes to each of the router's
//! networks once, an isolated port's included, and no further. And its
//! confirmed requests are answered by whichever router the table sent them
//! through (#3191).

use super::device_bindings::BindingFreshness;
use super::event_notifications_tests::local_broadcast_destination;
use super::event_recipient_route::RecipientRoute;
use super::*;
use crate::server::test_transport::{SendLog, SentFrame, TestTransport};
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort};
use bacnet_network::router_table::PortId;
use bacnet_npdu::Mac;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_objects::event::EventStateChange;
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::{EngineeringUnits, EventState, EventType};

/// The APDUs on `log`, past the router's own network messages.
fn apdus(log: &SendLog) -> Vec<SentFrame> {
    log.frames()
        .into_iter()
        .filter(|frame| frame.npdu.get(1).is_some_and(|control| control & 0x80 == 0))
        .collect()
}

/// A database whose AnalogInput 1 reports to Notification Class 0, whose
/// one recipient is the local broadcast.
fn database() -> ObjectDatabase {
    let mut db = clocked_test_database();
    let mut nc = NotificationClass::new(0, "NC-0").unwrap();
    nc.add_destination(local_broadcast_destination()).unwrap();
    db.add(Box::new(nc)).unwrap();
    db.add(Box::new(
        DeviceObject::new(DeviceConfig {
            identity: bacnet_objects::DeviceIdentity::default().with_name("Router device"),
            ..DeviceConfig::default()
        })
        .unwrap(),
    ))
    .unwrap();
    let mut ai = AnalogInputObject::new(1, "AI-1", EngineeringUnits::SQUARE_METERS).unwrap();
    ai.write_property(
        PropertyIdentifier::NOTIFY_TYPE,
        None,
        PropertyValue::Enumerated(NotifyType::ALARM.to_raw()),
        None,
    )
    .unwrap();
    db.add(Box::new(ai)).unwrap();
    db
}

/// A confirmed request to a station of network 9, bound through the router
/// at MAC 7: on a link of its own the server takes the answer from that
/// router alone (#2831), and on a router's application port from the one
/// the table sent the request through, at MAC 8, too. One to a station on
/// the router's own network is answered by that station alone, whatever
/// router the binding names.
#[tokio::test]
async fn a_routers_port_takes_the_answer_from_the_tables_router() {
    let link = || TestTransport::builder().local_mac(&[1]).build();
    let started = BACnetRouter::start(vec![RouterPort::new(link(), 1)], RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    assert!(!completed_through(&NetworkLayer::new(link()), 9, &[8]));
    assert!(completed_through(&NetworkLayer::new(link()), 9, &[7]));
    let port = NetworkLayer::new(port);
    assert!(completed_through(&port, 9, &[8]));
    // Station 5 of network 1, which the router is on, answers itself.
    assert!(!completed_through(&port, 1, &[8]));
    assert!(!completed_through(&port, 1, &[7]));
    assert!(completed_through(&port, 1, &[5]));
    router.stop().await.unwrap();
}

/// Whether an acknowledgement that arrives from link station `from`
/// completes a request sent on `link` to station 5 of `network`, bound
/// through the router at MAC 7.
fn completed_through<T: TransportPort + 'static>(
    link: &NetworkLayer<T>,
    network: u16,
    from: &[u8],
) -> bool {
    let route = RecipientRoute::BoundRoutedUnicast {
        network,
        mac: MacAddr::from_slice(&[5]),
        router: MacAddr::from_slice(&[7]),
        freshness: BindingFreshness::Configured,
        one_station: false,
    };
    let route = route.into_confirmed(|_| false).ok().unwrap();
    let transactions = NotificationTransactions::new();
    let service_choice = ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION;
    let (operation, _answer) = transactions
        .reserve(route.canonical_peer.clone(), service_choice)
        .unwrap();
    route.record_next_hop(link, &operation);
    let station = NpduAddress {
        network,
        mac_address: MacAddr::from_slice(&[5]),
    };
    let ack = Apdu::SimpleAck(SimpleAck {
        invoke_id: operation.invoke_id(),
        service_choice,
    });
    transactions.admit_terminal(from, Some(&station), None, &ack)
}

/// The router on network 1 (MAC 1) and isolated network 2 (MAC 2), with
/// network 9 learned beyond network 1 through the router at MAC 7. The
/// server on the application entity sends one TO_OFFNORMAL
/// notification: network 1 and network 2 each see one copy, as that link's
/// broadcast with no DNET, and nothing goes toward network 9.
#[tokio::test(start_paused = true)]
async fn a_local_broadcast_notification_reaches_each_attached_network_once() {
    // Each link stays open while the test holds its sender: a port whose
    // link closes ends its dispatch, and the router with its last one.
    let (links, _inbound): (Vec<TestTransport>, Vec<_>) = (1..=2)
        .map(|mac| {
            let (inbound, rx) = tokio::sync::mpsc::channel(4);
            let link = TestTransport::builder()
                .local_mac(&[mac])
                .inbound(rx)
                .build();
            (link, inbound)
        })
        .unzip();
    let logs: Vec<SendLog> = links.iter().map(TestTransport::sent).collect();
    let ports = links
        .into_iter()
        .zip([1, 2])
        .map(|(link, network)| RouterPort::new(link, network).isolated(network == 2))
        .collect();
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (mut router, port, _) = started.into_application_port();
    let now = router.now();
    assert!(
        router
            .table()
            .add_learned(9, PortId(0), Mac::from_array([7]), now)
    );

    let network = Arc::new(NetworkLayer::new(port));
    let db = Arc::new(RwLock::new(database()));
    let comm_state = Arc::new(CommState::default());
    let suppressions = Arc::default();
    let learned_routers = Arc::new(RouterLearning::new());
    let notifications = NotificationTransactions::new();
    let device_bindings = Arc::new(RwLock::new(
        super::device_bindings::DeviceBindingTable::new(),
    ));
    let device = crate::server::event_delivery::fixture_device(&db).await;
    let ctx = EventDelivery {
        db: &db,
        network: &network,
        comm_state: &comm_state,
        learned_routers: &learned_routers,
        notification_transactions: &notifications,
        device_bindings: &device_bindings,
        suppressions: &suppressions,
        retry_timeout_ms: 1000,
        local_apdu_capacity: 1476,
        device,
    };
    let oid = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    BACnetServer::<bacnet_network::router::RouterApplicationPort>::build_and_send_event_notification_with_bindings(
        &ctx,
        &oid,
        (
            EventStateChange {
                from: EventState::NORMAL,
                to: EventState::HIGH_LIMIT,
            },
            EventType::OUT_OF_RANGE,
        ),
    )
    .await;
    // The router's port senders take their copies from its queues.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    for (log, network) in logs.iter().zip([1, 2]) {
        let sent = apdus(log);
        let [copy] = sent.as_slice() else {
            panic!("network {network}: one APDU, not {sent:?}")
        };
        assert!(copy.broadcast, "network {network}: the link's broadcast");
        assert!(copy.decode_npdu().destination.is_none(), "no DNET");
        assert!(matches!(
            copy.apdu(),
            Apdu::UnconfirmedRequest(request)
                if request.service_choice
                    == UnconfirmedServiceChoice::UNCONFIRMED_EVENT_NOTIFICATION
        ));
        assert!(log.unicasts().is_empty(), "nothing toward network 9");
    }
    router.stop().await.unwrap();
}
