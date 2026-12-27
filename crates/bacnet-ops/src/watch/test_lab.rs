//! The hub's test lab: an in-process device over a loopback link, behind a
//! client link that records what it sends and can play a misbehaving
//! device (silent, refusing RPM, failing batches, swallowing subscriptions).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest, encode_apdu};
use bacnet_encoding::constructed::decode_cov_subscription;
use bacnet_objects::analog::AnalogInputObject;
use bacnet_objects::binary::BinaryValueObject;
use bacnet_objects::device_identity::{DeviceIdentity, build_database_with_extra};
use bacnet_objects::notification_class::NotificationClass;
use bacnet_objects::traits::BACnetObject;
use bacnet_server::server::BACnetServer;
use bacnet_services::cov::CovNotificationRequest;
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::test_transport::{TestTransport, TestTransportHandle};
use bacnet_types::constructed::{BACnetCOVSubscription, BACnetPropertyValue};
use bacnet_types::enums::{
    EngineeringUnits, ObjectType, PropertyIdentifier, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::request_settings::RequestSettings;
use bytes::BytesMut;
use tokio::time::Instant;

use super::hub::{Hub, WatchOptions};
use super::{Point, Watched};

pub(super) mod altered;
mod held;
mod link;
mod quirks;
mod silent;
mod turns;

use crate::client::Client;
use crate::limits::RequestLimits;
use link::{inject, link};
pub(super) use quirks::Quirks;
pub(super) use silent::Lost;
pub(super) use turns::Turns;

pub(super) const LAB: u32 = 1001;

/// Where the lab device answers.
pub(super) fn lab_at() -> crate::DeviceAddress {
    crate::DeviceAddress::local(&[2]).unwrap()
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
    sent: Arc<Mutex<Vec<(u8, Instant, u8)>>>,
    /// Frames from the lab device's MAC, as another device there sends.
    link: TestTransportHandle,
}

pub(super) fn oid(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

pub(super) fn ai(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::ANALOG_INPUT, instance)
}

/// A notification class, which takes no COV subscription.
pub(super) fn nc(instance: u32) -> ObjectIdentifier {
    oid(ObjectType::NOTIFICATION_CLASS, instance)
}

pub(super) fn object(object: ObjectIdentifier) -> Point {
    Point {
        device: super::Binding::At(lab_at()),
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
        Self::start_holding(3, options, client, requests).await
    }

    /// [`start_asking`](Self::start_asking), the device holding `inputs`
    /// Analog Inputs, from AI 1.
    pub(super) async fn start_holding(
        inputs: u32,
        options: WatchOptions,
        client: ClientOptions,
        requests: RequestSettings,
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
        objects.push(Box::new(BinaryValueObject::new(1, "BV 1").unwrap()));
        for instance in 0..=3 {
            objects.push(Box::new(
                NotificationClass::new(instance, format!("NC {instance}")).unwrap(),
            ));
        }
        let database = build_database_with_extra(&identity, objects).unwrap();
        let (client_port, server_port) = LoopbackTransport::pair(vec![1], vec![2]);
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
        let (port, link) = link(client_port, Arc::clone(&quirks), Arc::clone(&sent));
        let low = BACnetClient::start_with_options(config, port, client)
            .await
            .unwrap();
        low.add_device(LAB, &[2]).await.unwrap();
        let client = Client::new(Arc::new(low), Arc::new(RequestLimits::new(0)));
        let hub = Hub::new(client.clone(), options).unwrap();
        Self {
            hub,
            client,
            server,
            quirks,
            sent,
            link,
        }
    }

    /// An I-Am for device `instance` from the lab device's MAC: another
    /// device announcing itself there when `instance` isn't [`LAB`].
    pub(super) fn announce(&self, instance: u32) {
        let mut service = BytesMut::new();
        IAmRequest {
            object_identifier: oid(ObjectType::DEVICE, instance),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            vendor_id: 42,
        }
        .encode(&mut service);
        self.unconfirmed(UnconfirmedServiceChoice::I_AM, service);
    }

    /// An UnconfirmedCOVNotification from the lab device's MAC to
    /// subscriber `process`, as from device `instance`: `object`'s
    /// Present_Value is `value`.
    pub(super) fn notify(&self, process: u32, instance: u32, object: ObjectIdentifier, value: f32) {
        let real = [&[0x44][..], &value.to_be_bytes()].concat();
        let values = vec![(PropertyIdentifier::PRESENT_VALUE, real)];
        self.notify_values(process, instance, object, values);
    }

    /// An UnconfirmedCOVNotification from the lab device's MAC to
    /// subscriber `process`, as from device `instance`, about `object`,
    /// carrying `values` (encoded).
    pub(super) fn notify_values(
        &self,
        process: u32,
        instance: u32,
        object: ObjectIdentifier,
        values: Vec<(PropertyIdentifier, Vec<u8>)>,
    ) {
        let mut service = BytesMut::new();
        CovNotificationRequest {
            subscriber_process_identifier: process,
            initiating_device_identifier: oid(ObjectType::DEVICE, instance),
            monitored_object_identifier: object,
            time_remaining: 300,
            list_of_values: values
                .into_iter()
                .map(|(property_identifier, value)| BACnetPropertyValue {
                    property_identifier,
                    property_array_index: None,
                    value,
                    priority: None,
                })
                .collect(),
        }
        .encode(&mut service)
        .unwrap();
        self.unconfirmed(
            UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION,
            service,
        );
    }

    fn unconfirmed(&self, service_choice: UnconfirmedServiceChoice, service: BytesMut) {
        let apdu = Apdu::UnconfirmedRequest(UnconfirmedRequest {
            service_choice,
            service_request: service.freeze(),
        });
        let mut frame = BytesMut::from(&[1u8, 0][..]);
        encode_apdu(&mut frame, &apdu).unwrap();
        inject(&self.link, frame.to_vec());
    }

    /// Give the client's discovery table a router to [`routed_at`]'s
    /// network: the lab device's MAC.
    pub(super) async fn route(&self) {
        let config = bacnet_client::discovery::RoutedDeviceConfig {
            instance: 2002,
            router_mac: vec![2],
            remote_network: 9,
            remote_mac: vec![7],
            max_apdu_length: 1476,
            segmentation_supported: bacnet_types::enums::Segmentation::NO_SEGMENTATION,
            max_segments_accepted: None,
        };
        self.client
            .low_level()
            .add_routed_device(config)
            .await
            .unwrap();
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

    /// Change what the device leaves unanswered from here.
    pub(super) fn silent(&self, change: impl FnOnce(&mut silent::Silent)) {
        change(&mut self.quirks.silent.lock().unwrap());
    }

    /// The requests the device left unanswered at or after `from`, by
    /// [`silent`](Self::silent).
    pub(super) fn lost(&self, from: Instant) -> Vec<silent::Lost> {
        let silent = self.quirks.silent.lock().unwrap();
        let lost = silent.lost.iter().filter(|lost| lost.at >= from);
        lost.cloned().collect()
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

/// Let the lab's tasks run: paused time moves on only when all are idle.
pub(super) async fn settle() {
    tokio::time::sleep(Duration::from_millis(50)).await;
}
