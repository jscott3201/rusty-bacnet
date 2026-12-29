//! Which answers count for a request to a station on one of the router's own
//! networks (#3191), beside `router_application_node_paths.rs`. The station
//! answers itself, so its answer arrives from its own MAC. Another station
//! can name it in SNET and SADR and guess the invoke ID; that answer
//! completes nothing and is counted.

use std::time::Duration;

use bacnet_encoding::apdu::{AbortPdu, Apdu, ErrorPdu, RejectPdu, SimpleAck, encode_apdu};
use bacnet_encoding::npdu::{Npdu, NpduAddress, encode_npdu};
use bacnet_network::router::{BACnetRouter, RouterOptions, RouterPort, SourceSelection};
use bacnet_network::router_table::PortId;
use bacnet_npdu::Mac;
use bacnet_server::server::BACnetServer;
use bacnet_test_support::wait_until;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    AbortReason, ConfirmedServiceChoice, ErrorClass, ErrorCode, RejectReason,
};
use bacnet_types::primitives::PropertyValue;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc::channel;
use tokio::time::sleep;

use crate::router_application_node::sensor;
use crate::router_application_node_paths::{Site, alarming, i_am, site_from, subscribe};

/// The recipient's MAC on network 1, and another station's there.
const STATION: u8 = 5;
const STRANGER: u8 = 66;

/// `apdu` in an NPDU, from `source` and to `destination` where given.
fn npdu(apdu: &Apdu, source: Option<NpduAddress>, destination: Option<NpduAddress>) -> Bytes {
    let mut payload = BytesMut::new();
    encode_apdu(&mut payload, apdu).unwrap();
    let npdu = Npdu {
        expecting_reply: matches!(apdu, Apdu::ConfirmedRequest(_)),
        source,
        destination,
        payload: payload.freeze(),
        ..Npdu::default()
    };
    let mut frame = BytesMut::new();
    encode_npdu(&mut frame, &npdu).unwrap();
    frame.freeze()
}

/// `npdu` as it arrives from link station `from`.
fn frame(npdu: Bytes, from: u8) -> ReceivedNpdu {
    ReceivedNpdu::unverified(npdu, MacAddr::from_slice(&[from]), false, vec![], None)
}

impl Site {
    /// The recipient sends `apdu` to the router, with no SNET.
    async fn says(&self, apdu: &Apdu) {
        let frame = frame(npdu(apdu, None, None), STATION);
        self.link.inbound.send(frame).await.unwrap();
    }

    /// The next confirmed request to the recipient, as sent.
    async fn next_request(&self, service: ConfirmedServiceChoice) -> (u8, Option<NpduAddress>) {
        let mut found = None;
        wait_until("a request to the recipient", async || {
            found = self.requests(service).pop();
            found.is_some()
        })
        .await;
        found.unwrap()
    }

    /// The invoke ID and source of every `service` request sent to the
    /// recipient since the last look.
    fn requests(&self, service: ConfirmedServiceChoice) -> Vec<(u8, Option<NpduAddress>)> {
        let sent = self.link.sent.take();
        let sent = (sent.iter()).filter(|frame| !frame.decode_npdu().is_network_message());
        sent.filter_map(|frame| match frame.apdu() {
            Apdu::ConfirmedRequest(request) if request.service_choice == service => {
                assert_eq!(frame.mac.as_slice(), [STATION]);
                Some((request.invoke_id, frame.decode_npdu().source))
            }
            _ => None,
        })
        .collect()
    }

    /// Set the sensor off, and bind the recipient's Device from its I-Am.
    async fn alarm(&self) {
        let server = self.node.server().unwrap();
        let sensor = sensor();
        let above = server.set_present_value_local(&sensor, PropertyValue::Real(90.0));
        let heard = async {
            // The node's Who-Is for the device is out by now.
            sleep(Duration::from_millis(100)).await;
            self.says(&i_am()).await;
        };
        let (above, ()) = tokio::join!(above, heard);
        above.unwrap();
    }

    /// The node's `service` request to the recipient outlives every answer
    /// form from the stranger that names the recipient, each counted, and
    /// ends with the recipient's own acknowledgement.
    async fn only_the_station_answers(&self, service: ConfirmedServiceChoice) {
        let (invoke_id, source) = self.next_request(service).await;
        assert_eq!(source, None);
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: service,
        });
        let forged = [
            ack.clone(),
            Apdu::Error(ErrorPdu {
                invoke_id,
                service_choice: service,
                error_class: ErrorClass::SERVICES,
                error_code: ErrorCode::OTHER,
                error_data: Bytes::new(),
            }),
            Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason: RejectReason::OTHER,
            }),
            Apdu::Abort(AbortPdu {
                sent_by_server: true,
                invoke_id,
                abort_reason: AbortReason::OTHER,
            }),
        ];
        let named = NpduAddress {
            network: 1,
            mac_address: MacAddr::from_slice(&[STATION]),
        };
        let server = self.node.server().unwrap();
        for (refused, answer) in (1..).zip(&forged) {
            let frame = frame(npdu(answer, Some(named.clone()), None), STRANGER);
            self.link.inbound.send(frame).await.unwrap();
            sleep(Duration::from_millis(10)).await;
            assert_eq!(self.node.active_leases(), 1, "{answer:?} was taken");
            assert_eq!(server.off_path_answer_drops(), refused, "{answer:?}");
        }
        self.says(&ack).await;
        sleep(Duration::from_millis(10)).await;
        assert_eq!(self.node.active_leases(), 0, "{service:?} still waits");
        assert_eq!(server.off_path_answer_drops(), 4);
        sleep(Duration::from_secs(60)).await;
        assert!(self.requests(service).is_empty(), "sent again");
    }
}

/// A COV subscriber on network 1 acknowledges its notification itself.
#[tokio::test(start_paused = true)]
async fn only_an_attached_subscriber_answers_its_cov_notification() {
    let server = BACnetServer::generic_builder();
    let site = site_from(SourceSelection::EgressPort, server, |_| {}).await;
    site.says(&subscribe()).await;
    site.only_the_station_answers(ConfirmedServiceChoice::CONFIRMED_COV_NOTIFICATION)
        .await;
    site.stop().await;
}

/// So does an event notification's recipient Device there, bound from its
/// I-Am.
#[tokio::test(start_paused = true)]
async fn only_an_attached_recipient_answers_its_event_notification() {
    let server = BACnetServer::generic_builder();
    let site = site_from(SourceSelection::EgressPort, server, alarming).await;
    site.alarm().await;
    site.only_the_station_answers(ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION)
        .await;
    site.stop().await;
}

/// The limit `RouterApplicationPort::with_source` documents. The node's
/// requests name the router's address on network 2, so the recipient on
/// network 1 may answer by any router it knows to network 2. It takes
/// another one, at MAC 7, which passes the answer back over network 1.
/// That answer can't be told from a forged one: it is refused and counted
/// for each attempt, and the notification ends with its retries.
#[tokio::test(start_paused = true)]
async fn an_attached_stations_answer_by_another_router_is_refused() {
    let server = BACnetServer::generic_builder();
    let site = site_from(SourceSelection::Port(PortId(1)), server, alarming).await;

    // The other router, whose way to network 2 is the node's router.
    let link = |mac: u8| {
        let (inbound, rx) = channel::<ReceivedNpdu>(4);
        let transport = TestTransport::builder().local_mac(&[mac]).inbound(rx);
        (transport.build(), inbound)
    };
    let ((near, near_in), (away, _away_in)) = (link(7), link(1));
    let passed_on = near.sent();
    let ports = vec![RouterPort::new(near, 1), RouterPort::new(away, 3)];
    let mut other = BACnetRouter::start(ports, RouterOptions::new())
        .await
        .unwrap()
        .router;
    let now = other.now();
    assert!(
        other
            .table()
            .add_learned(2, PortId(0), Mac::from_array([1]), now)
    );

    site.alarm().await;
    let service = ConfirmedServiceChoice::CONFIRMED_EVENT_NOTIFICATION;
    let server = site.node.server().unwrap();
    // The first attempt and the default three retries.
    for attempt in 1..=4 {
        let (invoke_id, source) = site.next_request(service).await;
        assert_eq!(source.as_ref().map(|source| source.network), Some(2));
        let ack = Apdu::SimpleAck(SimpleAck {
            invoke_id,
            service_choice: service,
        });
        near_in
            .send(frame(npdu(&ack, None, source), STATION))
            .await
            .unwrap();
        let mut relayed = None;
        wait_until("the other router passes the answer on", async || {
            relayed = (passed_on.take().into_iter())
                .find(|frame| !frame.decode_npdu().is_network_message());
            relayed.is_some()
        })
        .await;
        let relayed = relayed.unwrap();
        assert_eq!(relayed.mac.as_slice(), [1]);
        let from = relayed.decode_npdu().source.unwrap();
        assert_eq!(
            (from.network, from.mac_address.as_slice()),
            (1, &[STATION][..])
        );
        site.link
            .inbound
            .send(frame(relayed.npdu, 7))
            .await
            .unwrap();
        sleep(Duration::from_millis(10)).await;
        assert_eq!(server.off_path_answer_drops(), attempt);
        assert_eq!(site.node.active_leases(), 1);
    }
    sleep(Duration::from_secs(60)).await;
    assert_eq!(site.node.active_leases(), 0);
    assert!(site.requests(service).is_empty(), "sent again");
    other.stop().await.unwrap();
    site.stop().await;
}
