//! The way each renewal goes (#3188): to a station named by its address
//! through the router its discovery-table row names then, and the way used
//! last while there is no row; to one whose router the caller named, through
//! that router. [`ManagedCovSubscription::station`] says which it was, for
//! the cancel.

use std::sync::atomic::{AtomicU8, Ordering};

use bacnet_encoding::apdu::RejectPdu;
use bacnet_services::cov::SubscribeCOVPropertyRequest;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::enums::{AbortReason, RejectReason};

use super::*;
use crate::client::routed_path_limit_tests::inject_apdu;
use crate::host::{renewal_error, with_known_router};

/// Another router to the station's network.
const OTHER: [u8; 1] = [0x03];

/// Where a request of the subscription went: the MAC on this link, and the
/// station's address behind it.
type Sent = (MacAddr, Option<(u16, MacAddr)>, Asked);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// A subscription, the first or a renewal.
    Subscribe,
    Cancel,
}

/// A client, and the requests it sent, each acknowledged at once by the
/// station through whatever it was sent to, but for `dead` and `refused`.
struct Link {
    client: Arc<BACnetClient<TestTransport>>,
    sent: mpsc::UnboundedReceiver<Sent>,
    /// A router that passes nothing on.
    dead: Arc<AtomicU8>,
    /// A router behind which another station has the address, which refuses
    /// the service.
    refused: Arc<AtomicU8>,
}

fn asked(service: ConfirmedServiceChoice, request: &[u8]) -> Asked {
    let lifetime = if service == ConfirmedServiceChoice::SUBSCRIBE_COV {
        SubscribeCOVRequest::decode(request).unwrap().lifetime
    } else {
        assert_eq!(service, ConfirmedServiceChoice::SUBSCRIBE_COV_PROPERTY);
        let request = SubscribeCOVPropertyRequest::decode(request).unwrap();
        request.lifetime
    };
    match lifetime {
        Some(_) => Asked::Subscribe,
        None => Asked::Cancel,
    }
}

impl Link {
    async fn start() -> Self {
        let (inbound, inbound_rx) = mpsc::channel(16);
        let (log, sent) = mpsc::unbounded_channel();
        let dead = Arc::new(AtomicU8::new(0));
        let down = Arc::clone(&dead);
        let refused = Arc::new(AtomicU8::new(0));
        let refuses = Arc::clone(&refused);
        let transport = TestTransport::builder()
            .local_mac(&CLIENT)
            .inbound(inbound_rx)
            .on_send(move |frame| {
                let npdu = decode_npdu(frame.npdu).unwrap();
                let to = npdu.destination.map(|to| (to.network, to.mac_address));
                let Apdu::ConfirmedRequest(request) = decode_apdu(npdu.payload).unwrap() else {
                    panic!("expected a confirmed request");
                };
                let asked = asked(request.service_choice, &request.service_request);
                let _ = log.send((frame.mac.clone(), to.clone(), asked));
                let answered = frame.mac[..] != [down.load(Ordering::Relaxed)];
                let answer = match frame.mac[..] == [refuses.load(Ordering::Relaxed)] {
                    true => Apdu::Reject(RejectPdu {
                        invoke_id: request.invoke_id,
                        reject_reason: RejectReason::UNRECOGNIZED_SERVICE,
                    }),
                    false => Apdu::SimpleAck(SimpleAck {
                        invoke_id: request.invoke_id,
                        service_choice: request.service_choice,
                    }),
                };
                let inbound = inbound.clone();
                async move {
                    if answered {
                        let from = to.as_ref().map(|(network, mac)| (*network, &mac[..]));
                        inject_apdu(&inbound, &frame.mac, from, answer).await;
                    }
                    Ok(())
                }
            })
            .build();
        let client = BACnetClient::generic_builder()
            .transport(transport)
            .apdu_timeout_ms(1000)
            .apdu_retries(0)
            .build()
            .await
            .unwrap();
        Self {
            client: Arc::new(client),
            sent,
            dead,
            refused,
        }
    }

    /// The station's row names `router` now, or there is none.
    fn row(&self, router: Option<[u8; 1]>) {
        let mut table = self.client.device_table.lock();
        table.clear();
        if let Some(router) = router {
            table.upsert(DiscoveredDevice {
                mac_address: MacAddr::from_slice(&router),
                ..device(Some((NETWORK, &STATION)))
            });
        }
    }

    async fn subscribe(
        &self,
        to: &Station,
        options: ManagedCovSubscriptionOptions,
    ) -> Result<ManagedCovSubscription, Error> {
        Arc::clone(&self.client)
            .manage_cov_subscription(to, 9, ai(1), false, 60, options)
            .await
    }

    /// The next request, a subscription, went to the station through
    /// `router`, and `managed` says so.
    async fn renewed_through(&mut self, managed: &ManagedCovSubscription, router: [u8; 1]) {
        self.goes_through(router, Asked::Subscribe).await;
        let way = Station::routed(&router, NETWORK, &STATION);
        assert_eq!(managed.station(), way);
        // Acknowledged before anything else changes.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    async fn goes_through(&mut self, router: [u8; 1], what: Asked) {
        let station = Some((NETWORK, MacAddr::from_slice(&STATION)));
        let sent = tokio::time::timeout(Duration::from_secs(60), self.sent.recv()).await;
        let sent = sent.expect("a request within a lifetime").unwrap();
        assert_eq!(sent, (MacAddr::from_slice(&router), station, what));
    }

    /// Stop `managed` and cancel to its station: the way is `router`.
    async fn cancelled_through(&mut self, managed: ManagedCovSubscription, router: [u8; 1]) {
        let station = managed.stop().await;
        let cancel = self.client.unsubscribe_cov(&station, 9, ai(1)).await;
        cancel.unwrap();
        self.goes_through(router, Asked::Cancel).await;
        assert!(self.sent.try_recv().is_err(), "nothing more");
    }
}

/// A row that goes, comes back with another router and goes again: each
/// renewal takes the row's router, or with none the last one's, and so does
/// the cancel.
#[tokio::test(start_paused = true)]
async fn a_station_named_by_its_address_is_looked_up_before_each_renewal() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    link.renewed_through(&managed, ROUTER).await;
    for (row, router) in [
        (None, ROUTER),
        (Some(OTHER), OTHER),
        (None, OTHER),
        (Some(ROUTER), ROUTER),
        (Some(OTHER), OTHER),
        (None, OTHER),
    ] {
        link.row(row);
        link.renewed_through(&managed, router).await;
    }
    link.cancelled_through(managed, OTHER).await;
}

/// A renewal between a look at the way and the stop changes it: the stop
/// gives the one it took.
#[tokio::test(start_paused = true)]
async fn the_stop_gives_the_way_of_a_renewal_that_came_before_it() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    link.goes_through(ROUTER, Asked::Subscribe).await;
    let before = managed.station();
    link.row(Some(OTHER));
    link.renewed_through(&managed, OTHER).await;
    let after = managed.stop().await;
    assert_eq!(before, Station::routed(&ROUTER, NETWORK, &STATION));
    assert_eq!(after, Station::routed(&OTHER, NETWORK, &STATION));
}

/// The same for a subscription to one property. The station's one-station
/// mark goes with every way.
#[tokio::test(start_paused = true)]
async fn a_subscription_to_a_property_follows_the_row_too() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let subscription = CovPropertySubscription {
        subscriber_process_identifier: 9,
        monitored_object_identifier: ai(1),
        confirmed: false,
        lifetime: std::num::NonZeroU32::new(60).unwrap(),
        monitored_property_identifier: PropertyIdentifier::PRESENT_VALUE,
        monitored_property_array_index: None,
        cov_increment: None,
    };
    let to = Station::remote(NETWORK, &STATION).one_station();
    let managed = Arc::clone(&link.client)
        .manage_cov_property_subscription(&to, subscription, renew_early())
        .await
        .unwrap();
    link.goes_through(ROUTER, Asked::Subscribe).await;
    link.row(Some(OTHER));
    link.goes_through(OTHER, Asked::Subscribe).await;
    let way = Station::routed(&OTHER, NETWORK, &STATION).one_station();
    assert_eq!(managed.station(), way);
    managed.stop().await;
}

/// A router the caller named stays the way, though the station's row names
/// another.
#[tokio::test(start_paused = true)]
async fn a_router_the_caller_named_stays_the_way() {
    let mut link = Link::start().await;
    link.row(Some(OTHER));
    let to = Station::routed(&ROUTER, NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    for _ in 0..3 {
        link.renewed_through(&managed, ROUTER).await;
    }
    link.row(None);
    link.renewed_through(&managed, ROUTER).await;
    link.cancelled_through(managed, ROUTER).await;
}

/// A renewal that found the router dead was the last one, and the way it
/// took is the way for the cancel.
#[tokio::test(start_paused = true)]
async fn a_failed_renewal_is_the_last_way_too() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    link.renewed_through(&managed, ROUTER).await;
    link.dead.store(OTHER[0], Ordering::Relaxed);
    link.row(Some(OTHER));
    link.renewed_through(&managed, OTHER).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(managed.is_finished());
    let timed_out = |error: &Error| {
        let reason = AbortReason::TSM_TIMEOUT;
        matches!(error, Error::Remote(RemoteError::Abort { reason: r }) if *r == reason)
    };
    assert!(failed(&managed, timed_out));
    link.dead.store(0, Ordering::Relaxed);
    link.cancelled_through(managed, OTHER).await;
}

/// `managed` ended with a renewal that failed as `error` tells, and its event
/// has the error's text.
fn failed(managed: &ManagedCovSubscription, error: impl Fn(&Error) -> bool) -> bool {
    assert!(managed.is_finished());
    let failure = renewal_error(managed).expect("an error");
    let text = failure.to_string();
    let event = ManagedCovSubscriptionEvent::RenewalFailed { error: text };
    assert_eq!(managed.last_event(), Some(event));
    error(failure)
}

/// A renewal that the station refused has the station's answer as its error.
#[tokio::test(start_paused = true)]
async fn a_refused_renewal_has_the_stations_answer() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    link.renewed_through(&managed, ROUTER).await;
    assert!(renewal_error(&managed).is_none());
    link.refused.store(OTHER[0], Ordering::Relaxed);
    link.row(Some(OTHER));
    link.renewed_through(&managed, OTHER).await;
    tokio::time::sleep(Duration::from_millis(1)).await;
    let refused = |error: &Error| matches!(error, Error::Remote(RemoteError::Reject { .. }));
    assert!(failed(&managed, refused));
}

/// The hub's own start: the router it knows is the way while the table has
/// no row for the station, from the first request on, and a row that comes
/// names it instead. A station named in another form doesn't take it.
#[tokio::test(start_paused = true)]
async fn a_known_router_is_the_way_while_there_is_no_row() {
    let known = || with_known_router(renew_early(), MacAddr::from_slice(&ROUTER));
    let mut link = Link::start().await;
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, known()).await.unwrap();
    link.renewed_through(&managed, ROUTER).await;
    link.renewed_through(&managed, ROUTER).await;
    link.row(Some(OTHER));
    link.renewed_through(&managed, OTHER).await;
    link.row(None);
    link.renewed_through(&managed, OTHER).await;
    link.cancelled_through(managed, OTHER).await;

    // A row at the start goes before it.
    link.row(Some(OTHER));
    let managed = link.subscribe(&to, known()).await.unwrap();
    link.renewed_through(&managed, OTHER).await;
    link.cancelled_through(managed, OTHER).await;

    let named = Station::routed(&OTHER, NETWORK, &STATION);
    let managed = link.subscribe(&named, known()).await.unwrap();
    link.renewed_through(&managed, OTHER).await;
    link.cancelled_through(managed, OTHER).await;
    let local = Station::local(&STATION);
    let managed = link.subscribe(&local, known()).await.unwrap();
    assert_eq!(managed.station(), local);
    let (mac, behind, _) = link.sent.recv().await.unwrap();
    assert_eq!((&mac[..], behind), (&STATION[..], None));
    managed.stop().await;
}

/// Once the client knows that its own network is the station's, a renewal
/// goes to it on this link.
#[tokio::test(start_paused = true)]
async fn a_renewal_finds_its_station_on_this_link() {
    let mut link = Link::start().await;
    link.row(Some(ROUTER));
    let to = Station::remote(NETWORK, &STATION);
    let managed = link.subscribe(&to, renew_early()).await.unwrap();
    link.renewed_through(&managed, ROUTER).await;
    link.client
        .network
        .local_network_number()
        .publish(bacnet_types::network_number::NetworkNumber::configured(NETWORK).unwrap());
    let sent = link.sent.recv().await.unwrap();
    let here = (MacAddr::from_slice(&STATION), None, Asked::Subscribe);
    assert_eq!(sent, here);
    assert_eq!(managed.station(), Station::local(&STATION));
    managed.stop().await;
}
