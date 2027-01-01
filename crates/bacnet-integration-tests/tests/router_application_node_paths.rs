//! The way an answer takes on a router's application port (#3191), beside
//! `router_application_node_roles.rs`. Network 9 lies behind two routers on
//! network 1: R1, through which its devices are heard, and R2, which the
//! router's own table names. A request the node sends goes by the table,
//! through R2, and its answer comes back that way; a request it receives
//! through R1 is answered through R1, by its reply plan. The stations of
//! network 1 itself are in `router_application_node_attached.rs`.

use std::time::Duration;

use bacnet_encoding::apdu::{Apdu, ConfirmedRequest, SimpleAck, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, encode_npdu};
use bacnet_endpoint::Node;
use bacnet_endpoint::link::Prebuilt;
use bacnet_network::router::{
    BACnetRouter, RouterApplicationPort, RouterOptions, RouterPort, SourceSelection,
};
use bacnet_network::router_table::PortId;
use bacnet_npdu::Mac;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::notification_class::NotificationClass;
use bacnet_server::server::{BACnetServer, RequestAdmissionPolicy, ServerBuilder};
use bacnet_services::common::BACnetPropertyValue;
use bacnet_services::cov::{CovNotificationRequest, SubscribeCOVRequest};
use bacnet_services::read_property::ReadPropertyRequest;
use bacnet_services::who_is::IAmRequest;
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SendLog, SentFrame, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::bitstring::{DaysOfWeek, EventTransitionBits};
use bacnet_types::constructed::{BACnetDestination, BACnetRecipient};
use bacnet_types::enums::{
    ConfirmedServiceChoice, PropertyIdentifier, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::primitives::{PropertyValue, Time};
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc::{Sender, channel};
use tokio::time::sleep;

use crate::router_application_node::{device, hosted, sensor};
use crate::router_application_node_roles::NODE;

/// The network behind R1 and R2, and their MACs on network 1.
const FAR: u16 = 9;
const R1: [u8; 1] = [7];
const R2: [u8; 1] = [8];
/// The device there, and its MAC.
pub(crate) const DEVICE: u32 = 91;
const AT: u8 = 0x33;

/// Network 1's link, with R1 and R2 on it.
pub(crate) struct Link {
    pub(crate) inbound: Sender<ReceivedNpdu>,
    pub(crate) sent: SendLog,
}

impl Link {
    /// Have the router at `from` relay `apdu` from station `mac` of network
    /// [`FAR`].
    async fn relay(&self, from: [u8; 1], mac: u8, apdu: &Apdu) {
        let mut payload = BytesMut::new();
        encode_apdu(&mut payload, apdu).unwrap();
        let npdu = Npdu {
            expecting_reply: matches!(apdu, Apdu::ConfirmedRequest(_)),
            source: Some(NpduAddress {
                network: FAR,
                mac_address: MacAddr::from_slice(&[mac]),
            }),
            payload: payload.freeze(),
            ..Npdu::default()
        };
        let mut frame = BytesMut::new();
        encode_npdu(&mut frame, &npdu).unwrap();
        let from = MacAddr::from_slice(&from);
        let frame = ReceivedNpdu::unverified(frame.freeze(), from, false, vec![], None);
        self.inbound.send(frame).await.unwrap();
    }

    /// The next APDU sent for a station of network [`FAR`].
    async fn next(&self) -> ToFar {
        let mut found = None;
        wait_until("an APDU for the far network", async || {
            let mut sent = self.sent.lock();
            let first = (sent.iter()).position(|frame| for_far(frame).is_some());
            found = first.and_then(|first| for_far(&sent.remove(first)));
            found.is_some()
        })
        .await;
        found.unwrap()
    }

    /// Every APDU sent for a station of network [`FAR`] since the last look.
    fn drain(&self) -> Vec<ToFar> {
        self.sent.take().iter().filter_map(for_far).collect()
    }
}

/// An APDU sent to a station of network [`FAR`].
#[derive(Debug)]
struct ToFar {
    /// The router it was sent to.
    through: MacAddr,
    /// The station.
    to: u8,
    apdu: Apdu,
}

/// `frame`, when it takes an APDU to one station of network [`FAR`].
fn for_far(frame: &SentFrame) -> Option<ToFar> {
    let npdu = frame.decode_npdu();
    let to = npdu.destination.as_ref()?;
    (to.network == FAR && !npdu.is_network_message()).then(|| ToFar {
        through: frame.mac.clone(),
        to: to.mac_address[0],
        apdu: frame.apdu(),
    })
}

pub(crate) fn request(invoke_id: u8, service: ConfirmedServiceChoice, parameters: Bytes) -> Apdu {
    Apdu::ConfirmedRequest(ConfirmedRequest {
        segmented: false,
        more_follows: false,
        segmented_response_accepted: false,
        max_segments: None,
        max_apdu_length: 480,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice: service,
        service_request: parameters,
    })
}

/// The router, its node, and the link with R1 and R2 on it.
pub(crate) struct Site {
    router: BACnetRouter,
    pub(crate) node: Node<RouterApplicationPort>,
    pub(crate) link: Link,
    /// Network 2's link stays up while this is held.
    _other: Sender<ReceivedNpdu>,
}

/// The site, whose table has network [`FAR`] behind R2, with the node's
/// database as `extend` leaves it and `server`.
async fn site(
    server: ServerBuilder<RouterApplicationPort>,
    extend: impl FnOnce(&mut ObjectDatabase),
) -> Site {
    site_from(SourceSelection::EgressPort, server, extend).await
}

/// [`site`], whose requests name the router's address `source` selects.
pub(crate) async fn site_from(
    source: SourceSelection,
    server: ServerBuilder<RouterApplicationPort>,
    extend: impl FnOnce(&mut ObjectDatabase),
) -> Site {
    let link = |mac: u8| {
        let (inbound, rx) = channel(4);
        let transport = TestTransport::builder().local_mac(&[mac]).inbound(rx);
        (transport.build(), inbound)
    };
    let ((near, inbound), (other, _other)) = (link(1), link(2));
    let sent = near.sent();
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(other, 2)];
    let started = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap();
    let (router, port, _) = started.into_application_port();
    let now = router.now();
    assert!(
        router
            .table()
            .add_learned(FAR, PortId(0), Mac::from_array(R2), now)
    );
    let (identity, mut database) = hosted(NODE, 480);
    extend(&mut database);
    let node = Node::builder(Prebuilt::new(port.with_source(source)))
        .device(identity)
        .database(database)
        .server(server)
        .start()
        .await
        .unwrap();
    Site {
        router,
        node,
        link: Link { inbound, sent },
        _other,
    }
}

impl Site {
    /// The node sends its confirmed `service` request to R2. Device
    /// [`DEVICE`] acknowledges it, through R2 too, and that completes it:
    /// it is not sent again.
    async fn acknowledged_through_r2(&mut self, service: ConfirmedServiceChoice) {
        let sent = self.link.next().await;
        let Apdu::ConfirmedRequest(request) = &sent.apdu else {
            panic!("{sent:?}");
        };
        assert_eq!(request.service_choice, service);
        assert_eq!((sent.through.as_slice(), sent.to), (&R2[..], AT));
        let ack = SimpleAck {
            invoke_id: request.invoke_id,
            service_choice: service,
        };
        self.link.relay(R2, AT, &Apdu::SimpleAck(ack)).await;
        sleep(Duration::from_secs(1)).await;
        assert_eq!(self.node.active_leases(), 0, "{service:?} still waits");
        let server = self.node.server().unwrap();
        assert_eq!(server.off_path_answer_drops(), 0);
        sleep(Duration::from_secs(60)).await;
        let again = self.link.drain();
        assert!(again.is_empty(), "sent again: {again:?}");
    }

    /// The Simple-ACK of [`AT`]'s request 200, which came through R1, goes
    /// back through R1.
    async fn answered_through_r1(&self) {
        let sent = self.link.next().await;
        assert!(
            matches!(&sent.apdu, Apdu::SimpleAck(ack) if ack.invoke_id == 200),
            "{sent:?}"
        );
        assert_eq!((sent.through.as_slice(), sent.to), (&R1[..], AT));
    }

    pub(crate) async fn stop(mut self) {
        self.node.stop().await.unwrap();
        self.router.stop().await.unwrap();
    }
}

/// The sensor reports a high-limit alarm above 80 to Device [`DEVICE`],
/// confirmed.
pub(crate) fn alarming(db: &mut ObjectDatabase) {
    let mut class = NotificationClass::new(0, "Alarms").unwrap();
    class
        .add_destination(BACnetDestination {
            valid_days: DaysOfWeek::all(),
            from_time: Time {
                hour: 0,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            to_time: Time {
                hour: 23,
                minute: 59,
                second: 59,
                hundredths: 99,
            },
            recipient: BACnetRecipient::Device(device(DEVICE)),
            process_identifier: 1,
            issue_confirmed_notifications: true,
            transitions: EventTransitionBits::all(),
        })
        .unwrap();
    db.add(Box::new(class)).unwrap();
    let sensor = db.get_mut(&sensor()).unwrap();
    let bits = |unused_bits, bits| PropertyValue::BitString {
        unused_bits,
        data: vec![bits],
    };
    for (property, value) in [
        (PropertyIdentifier::HIGH_LIMIT, PropertyValue::Real(80.0)),
        (PropertyIdentifier::LOW_LIMIT, PropertyValue::Real(0.0)),
        (PropertyIdentifier::DEADBAND, PropertyValue::Real(1.0)),
        (PropertyIdentifier::LIMIT_ENABLE, bits(6, 0xC0)),
        (PropertyIdentifier::EVENT_ENABLE, bits(5, 0xE0)),
        (
            PropertyIdentifier::NOTIFICATION_CLASS,
            PropertyValue::Unsigned(0),
        ),
    ] {
        sensor.write_property(property, None, value, None).unwrap();
    }
}

/// Device [`DEVICE`]'s I-Am.
pub(crate) fn i_am() -> Apdu {
    let mut i_am = BytesMut::new();
    IAmRequest {
        object_identifier: device(DEVICE),
        max_apdu_length: 480,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        vendor_id: 42,
    }
    .encode(&mut i_am);
    Apdu::UnconfirmedRequest(bacnet_encoding::apdu::UnconfirmedRequest {
        service_choice: UnconfirmedServiceChoice::I_AM,
        service_request: i_am.freeze(),
    })
}

/// A subscription to the sensor's confirmed COV notifications, request 200.
pub(crate) fn subscribe() -> Apdu {
    let mut subscribe = BytesMut::new();
    SubscribeCOVRequest {
        subscriber_process_identifier: 1,
        monitored_object_identifier: sensor(),
        issue_confirmed_notifications: Some(true),
        lifetime: Some(3600),
    }
    .encode(&mut subscribe)
    .unwrap();
    let service = ConfirmedServiceChoice::SUBSCRIBE_COV;
    request(200, service, subscribe.freeze())
}

/// A recipient Device is heard through R1, and the table sends its event
/// notification through R2. Its acknowledgement comes back through R2 and
/// completes the notification, whichever router its I-Am came by.
#[tokio::test(start_paused = true)]
async fn an_acknowledgement_through_the_tables_router_completes_a_notification() {
    let mut site = site(BACnetServer::generic_builder(), alarming).await;
    let server = site.node.server().unwrap();
    let sensor = sensor();
    let above = server.set_present_value_local(&sensor, PropertyValue::Real(90.0));
    let heard = async {
        // The node's Who-Is for the device is out by now.
        sleep(Duration::from_millis(100)).await;
        site.link.relay(R1, AT, &i_am()).await;
    };
    let (above, ()) = tokio::join!(above, heard);
    above.unwrap();
    site.acknowledged_through_r2(ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION)
        .await;
    site.stop().await;
}

/// The same for a COV subscriber: its subscription comes through R1, the
/// table sends its notification through R2.
#[tokio::test(start_paused = true)]
async fn an_acknowledgement_through_the_tables_router_completes_a_cov_report() {
    let mut site = site(BACnetServer::generic_builder(), |_| {}).await;
    site.link.relay(R1, AT, &subscribe()).await;
    site.answered_through_r1().await;
    site.acknowledged_through_r2(ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION)
        .await;
    site.stop().await;
}

/// Sixty-four reads wait in the server, as many confirmed requests as it
/// handles at once by default, when a confirmed COV notification comes for
/// the client. Both answer by the port's one store of reply plans, and the
/// notification pushes none of the reads' out: each is answered through R1,
/// where it came from, and none by the table, through R2.
#[tokio::test(start_paused = true)]
async fn a_notification_to_the_client_leaves_the_servers_reply_plans() {
    const READS: u8 = 64;
    let policy = RequestAdmissionPolicy::default();
    assert_eq!(policy.max_confirmed_in_flight, usize::from(READS));
    // The recovery reserve comes on top, so that all of them are handled.
    let server = BACnetServer::generic_builder().request_admission_policy(RequestAdmissionPolicy {
        max_confirmed_in_flight: usize::from(READS) + policy.confirmed_recovery_reserve,
        ..policy
    });
    let site = site(server, |_| {}).await;
    let client = site.node.client().unwrap();
    let mut reports = client.cov_notifications();

    let mut read = BytesMut::new();
    ReadPropertyRequest {
        object_identifier: sensor(),
        property_identifier: PropertyIdentifier::OBJECT_NAME,
        property_array_index: None,
    }
    .encode(&mut read);
    let read = read.freeze();
    let database = site.node.server().unwrap().database().clone();
    let held = database.write().await;
    for station in 1..=READS {
        let read = request(station, ConfirmedServiceChoice::READ_PROPERTY, read.clone());
        site.link.relay(R1, station, &read).await;
        // Handled, as far as the database.
        sleep(Duration::from_millis(1)).await;
    }
    let mut report = BytesMut::new();
    CovNotificationRequest {
        subscriber_process_identifier: 1,
        initiating_device_identifier: device(DEVICE),
        monitored_object_identifier: sensor(),
        time_remaining: 60,
        list_of_values: vec![BACnetPropertyValue {
            property_identifier: PropertyIdentifier::PRESENT_VALUE,
            property_array_index: None,
            // Real 1.5.
            value: vec![0x44, 0x3F, 0xC0, 0, 0],
            priority: None,
        }],
    }
    .encode(&mut report)
    .unwrap();
    let service = ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION;
    let report = request(200, service, report.freeze());
    site.link.relay(R1, AT, &report).await;
    bounded(reports.recv()).await.unwrap();
    site.answered_through_r1().await;

    drop(held);
    let mut answers = Vec::new();
    wait_until("the reads are answered", async || {
        answers.extend(site.link.drain());
        answers.len() >= usize::from(READS)
    })
    .await;
    answers.sort_by_key(|answer| answer.to);
    for (station, answer) in (1..=READS).zip(&answers) {
        assert_eq!(answer.to, station);
        assert!(
            matches!(&answer.apdu, Apdu::ComplexAck(ack) if ack.invoke_id == station),
            "{answer:?}"
        );
        assert_eq!(answer.through.as_slice(), R1, "station {station}");
    }
    site.stop().await;
}
