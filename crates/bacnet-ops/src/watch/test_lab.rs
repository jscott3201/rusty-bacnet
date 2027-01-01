//! The hub's test lab: an in-process device over a loopback link, behind a
//! client link that records what it sends and can play a misbehaving
//! device (silent, refusing RPM, failing batches, swallowing subscriptions).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_client::discovery::RoutedDeviceConfig;
use bacnet_encoding::constructed::decode_cov_subscription;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::binary::BinaryValueObject;
use bacnet_objects::device_identity::{DeviceIdentity, build_database_with_extra};
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::BACnetServer;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::constructed::BACnetCOVSubscription;
use bacnet_types::enums::{EngineeringUnits, ObjectType, PropertyIdentifier, Segmentation};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::request_settings::RequestSettings;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use super::hub::{Hub, WatchOptions};
use super::{Point, Watched};

pub(super) mod altered;
mod held;
mod link;
mod quirks;
mod rest;
mod router;
mod silent;
mod turns;
mod unasked;
mod unnamed;

use crate::client::Client;
use crate::limits::RequestLimits;
use link::{Answers, link};
pub(super) use quirks::Quirks;
pub(super) use silent::{Lost, Noted, Silent};
pub(super) use turns::Turns;
pub(super) use unnamed::Unnamed;

pub(super) const LAB: u32 = 1001;

/// Where the lab device answers, unless a test puts it behind a router
/// ([`Place`]).
pub(super) fn lab_at() -> crate::DeviceAddress {
    Place::Local.address()
}

/// The network of a lab device behind a router.
const NETWORK: u16 = 7;

/// Where the lab device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Place {
    /// On the client's own network, at MAC 2.
    Local,
    /// At MAC 2 of network [`NETWORK`], behind a router that has that MAC
    /// on the client's.
    Routed,
    /// The same, the path there set to so many octets.
    RoutedBy(u16),
}

impl Place {
    pub(super) fn address(self) -> crate::DeviceAddress {
        match self {
            Self::Local => crate::DeviceAddress::local(&[2]).unwrap(),
            _ => crate::DeviceAddress::new(NETWORK, &[2]).unwrap(),
        }
    }
}

/// A station on network 9 behind the lab device's MAC, as a router, which
/// the lab device doesn't answer for.
pub(super) fn routed_at() -> crate::DeviceAddress {
    crate::DeviceAddress::new(9, &[7]).unwrap()
}

pub(super) const RPM: u8 = 14;
pub(super) const RP: u8 = 12;
pub(super) const SUBSCRIBE_COV: u8 = 5;
/// SubscribeCOVProperty.
pub(super) const SUBSCRIBE_COV_PROPERTY: u8 = 28;
/// ReadProperty.
pub(super) const READ_PROPERTY: u8 = 12;

/// The MAC of a station on the client's link besides the lab device's,
/// which only [`Quirks::elsewhere`] answers for.
pub(super) const ELSEWHERE: u8 = 9;

pub(super) struct Lab {
    pub(super) hub: Hub<TestTransport>,
    pub(super) client: Client<TestTransport>,
    pub(super) server: BACnetServer<LoopbackTransport>,
    pub(super) quirks: Arc<Quirks>,
    /// The lab device's address.
    pub(super) at: crate::DeviceAddress,
    sent: Arc<Mutex<Vec<(u8, Instant, u8)>>>,
    /// Frames from the lab device's MAC, as another device there sends.
    link: Answers,
    /// What holds the device's database while it rests ([`rest`]).
    rest: Option<JoinHandle<()>>,
}

pub(super) fn oid(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

pub(super) fn ai(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::ANALOG_INPUT, instance)
}

pub(super) fn bv(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::BINARY_VALUE, instance)
}

/// A notification class, which takes no COV subscription.
pub(super) fn nc(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::NOTIFICATION_CLASS, instance)
}

pub(super) fn object(object: ObjectIdentifier) -> Point {
    object_at(&lab_at(), object)
}

/// `object` of the device at `at`.
pub(super) fn object_at(at: &crate::DeviceAddress, object: ObjectIdentifier) -> Point {
    Point {
        device: super::Binding::At(at.clone()),
        object,
        watched: Watched::Object,
    }
}

impl Lab {
    /// The lab device holds AI 1-3 (10.0 %), BV 1, and notification
    /// classes 0-3. The client answers in 1 s with no retries.
    pub(super) async fn start(options: WatchOptions) -> Self {
        Self::start_with(options, ClientOptions::default()).await
    }

    /// [`start`](Self::start), the low-level client taking `client`.
    pub(super) async fn start_with(options: WatchOptions, client: ClientOptions) -> Self {
        let requests = RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0);
        Self::start_asking(options, client, requests).await
    }

    /// [`start_with`](Self::start_with), the client sending its requests as
    /// `requests` say.
    pub(super) async fn start_asking(
        options: WatchOptions,
        client: ClientOptions,
        requests: RequestSettings,
    ) -> Self {
        Self::start_holding((3, Place::Local), options, client, requests).await
    }

    /// [`start_asking`](Self::start_asking), the device holding `inputs`
    /// Analog Inputs, from AI 1, and as many Binary Values, at `place`.
    pub(super) async fn start_holding(
        holds: (u32, Place),
        options: WatchOptions,
        client: ClientOptions,
        requests: RequestSettings,
    ) -> Self {
        Self::start_paced(holds, options, client, (requests, 0)).await
    }

    /// [`start_holding`](Self::start_holding), the client sending at most
    /// `per_second` requests a second; 0 is no limit.
    pub(super) async fn start_paced(
        (inputs, place): (u32, Place),
        options: WatchOptions,
        client: ClientOptions,
        (requests, per_second): (RequestSettings, u32),
    ) -> Self {
        let identity = DeviceIdentity::new(LAB, 42).unwrap();
        let mut objects: Vec<Box<dyn BACnetObject>> = Vec::new();
        for instance in 1..=inputs {
            let mut point = AnalogInputObject::new(
                instance,
                format!("AI {instance}"),
                EngineeringUnits::PERCENT,
            )
            .unwrap();
            point.set_present_value(10.0);
            objects.push(Box::new(point));
        }
        for instance in 1..=inputs.max(1) {
            let name = format!("BV {instance}");
            objects.push(Box::new(BinaryValueObject::new(instance, name).unwrap()));
        }
        for instance in 0..=3 {
            objects.push(Box::new(
                NotificationClass::new(instance, format!("NC {instance}")).unwrap(),
            ));
        }
        let database = build_database_with_extra(&identity, objects).unwrap();
        let (client_port, mut server_port) = LoopbackTransport::pair(vec![1], vec![2]);
        if place != Place::Local {
            let (far, device) = LoopbackTransport::pair(vec![1], vec![2]);
            tokio::spawn(router::run(server_port, far));
            server_port = device;
        }
        let server = BACnetServer::generic_builder()
            .device(identity)
            .database(database)
            .transport(server_port)
            .build()
            .await
            .unwrap();
        let quirks = Arc::new(Quirks::default());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let config = ClientConfig {
            requests,
            ..ClientConfig::default()
        };
        let port = (client_port, place != Place::Local);
        let (port, link) = link(port, Arc::clone(&quirks), Arc::clone(&sent));
        let low = BACnetClient::start_with_options(config, port, client)
            .await
            .unwrap();
        match place {
            Place::Local => low.add_device(LAB, &[2]).await.unwrap(),
            _ => low
                .add_routed_device(routed(LAB, NETWORK, 2))
                .await
                .unwrap(),
        }
        if let Place::RoutedBy(octets) = place {
            let set = low.configure_routed_path_max_npdu(&[2], NETWORK, octets);
            set.unwrap();
        }
        let client = Client::new(Arc::new(low), Arc::new(RequestLimits::new(per_second)));
        let hub = Hub::new(client.clone(), options).unwrap();
        Self {
            hub,
            client,
            server,
            quirks,
            at: place.address(),
            sent,
            link,
            rest: None,
        }
    }

    /// Whether the device is off the link: it gets nothing, a broadcast
    /// neither, and its row in the client's table ages.
    pub(super) fn off_the_link(&self, away: bool) {
        self.quirks.muted.store(away, Ordering::Relaxed);
        self.quirks.away.store(away, Ordering::Relaxed);
    }

    /// Give the client's discovery table a router to [`routed_at`]'s
    /// network: the lab device's MAC.
    pub(super) async fn route(&self) {
        let low = self.client.low_level();
        low.add_routed_device(routed(2002, 9, 7)).await.unwrap();
    }

    /// The client doesn't know which device the lab device is. It does behind
    /// a router, as it would know no way there either.
    pub(super) async fn strange(&self) {
        if self.at.is_local() {
            self.client.low_level().clear_devices().await;
        }
    }

    /// `object` of the lab device, where it is.
    pub(super) fn object(&self, object: ObjectIdentifier) -> Point {
        object_at(&self.at, object)
    }

    /// Confirmed requests of `service` sent so far, at or after `from`.
    pub(super) fn sent(&self, service: u8, from: Instant) -> usize {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, at, _)| *s == service && *at >= from)
            .count()
    }

    /// Confirmed requests of `service` sent to the station at MAC
    /// `station` (the lab device's 2, or [`ELSEWHERE`]), at or after `from`.
    pub(super) fn sent_to(&self, service: u8, station: u8, from: Instant) -> usize {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, at, to)| *s == service && *at >= from && *to == station)
            .count()
    }

    /// When each confirmed request of `service` went.
    pub(super) fn sent_at(&self, service: u8) -> Vec<Instant> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, _, _)| *s == service)
            .map(|(_, at, _)| *at)
            .collect()
    }

    /// Every confirmed request's service, in order.
    pub(super) fn services(&self) -> Vec<u8> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|(s, _, _)| *s)
            .collect()
    }

    /// From here the device does nothing between the requests to it
    /// ([`rest`]), for a test that lasts hours of paused time. One that
    /// calls the server itself notifies [`Quirks::called`] first.
    pub(super) fn rest(&mut self) {
        self.rest = Some(rest::rest(self.server.database(), &self.quirks));
    }

    /// Change what the device leaves unanswered from here.
    pub(super) fn silent(&self, change: impl FnOnce(&mut silent::Silent)) {
        change(&mut self.quirks.silent.lock().unwrap());
    }

    /// Change how the device fails the question which instance it is.
    pub(super) fn unnamed(&self, change: impl FnOnce(&mut unnamed::Unnamed)) {
        change(&mut self.quirks.unnamed.lock().unwrap());
    }

    /// When the device had that question at or after `from`: alone, and in
    /// a ReadPropertyMultiple.
    pub(super) fn asked(&self, from: Instant) -> (Vec<Instant>, Vec<Instant>) {
        self.quirks.unnamed.lock().unwrap().asked(from)
    }

    /// When the device was asked alone for its time of restart, at or after
    /// `from`: once an hour, if it doesn't have it and is polled (#3233).
    pub(super) fn timed(&self, from: Instant) -> Vec<Instant> {
        let timed = self.quirks.timed.lock().unwrap();
        timed.iter().filter(|at| **at >= from).copied().collect()
    }

    /// The requests the device left unanswered at or after `from`, by
    /// [`silent`](Self::silent).
    pub(super) fn lost(&self, from: Instant) -> Vec<silent::Lost> {
        let silent = self.quirks.silent.lock().unwrap();
        let lost = silent.lost.iter().filter(|lost| lost.at >= from);
        lost.cloned().collect()
    }

    /// Note every read from here, for [`reads`](Self::reads).
    pub(super) fn note_reads(&self) {
        self.silent(|silent| silent.reads_noted = Some(Vec::new()));
    }

    /// The reads sent at or after `from`, answered or not, since
    /// [`note_reads`](Self::note_reads).
    pub(super) fn reads(&self, from: Instant) -> Vec<Noted> {
        let silent = self.quirks.silent.lock().unwrap();
        let noted = silent.reads_noted.iter().flatten();
        noted.filter(|read| read.at >= from).cloned().collect()
    }

    /// The device's subscription table.
    pub(super) async fn table(&self) -> Vec<BACnetCOVSubscription> {
        let value = self
            .server
            .read_local(
                &oid(ObjectType::DEVICE, LAB),
                PropertyIdentifier::ACTIVE_COV_SUBSCRIPTIONS,
                None,
            )
            .await
            .unwrap();
        let PropertyValue::ApplicationData(data) = value else {
            panic!("an encoded list: {value:?}");
        };
        let mut entries = Vec::new();
        let mut at = 0;
        while at < data.len() {
            let (entry, next) = decode_cov_subscription(&data, at).unwrap();
            entries.push(entry);
            at = next;
        }
        entries
    }

    /// Shut the lab's hub, take the low-level client back and stop it, then
    /// the device. Nothing else may hold the client by then. A pooled hub
    /// that ends with its last watch lets go of its own state first and
    /// leaves its notification receiver, which holds the low-level client,
    /// to end on its next poll (#3007). Paused time sees it end in
    /// [`settle`]; a test on real threads first awaits
    /// [`Client::shutdown_watches`], which joins the tasks of the client's
    /// hubs, those already ended included, and asserts it true: past its
    /// wait, a subscription's renewal it aborts lets go of the client only
    /// a moment later.
    pub(super) async fn stop(self) {
        assert!(self.hub.shutdown(Duration::from_secs(30)).await);
        drop(self.hub);
        if let Some(rest) = self.rest {
            rest.abort();
            let _ = rest.await;
        }
        let Some(low) = self.client.into_low_level() else {
            panic!("the hub let go of the client");
        };
        let Ok(low) = Arc::try_unwrap(low) else {
            panic!("the client holds the only low-level client");
        };
        low.stop().await.unwrap();
        let mut server = self.server;
        server.stop().await.unwrap();
    }
}

/// Device `instance` at MAC `mac` of `network`, behind the router at the lab
/// device's MAC.
pub(super) fn routed(instance: u32, network: u16, mac: u8) -> RoutedDeviceConfig {
    RoutedDeviceConfig {
        instance,
        router_mac: vec![2],
        remote_network: network,
        remote_mac: vec![mac],
        max_apdu_length: 1476,
        segmentation_supported: Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    }
}

/// Let the lab's tasks run: paused time moves on only when all are idle.
pub(super) async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}
