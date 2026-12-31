//! The hub's test site: many devices behind one router (#3188), and some on
//! the client's own network, each played by the client's link itself, so
//! hours of a site cost little.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_client::discovery::RoutedDeviceConfig;
use bacnet_encoding::npdu::{Npdu, NpduAddress, encode_npdu};
use bacnet_encoding::primitives;
use bacnet_npdu::NetworkMessageType;
use bacnet_services::cov::SubscribeCOVRequest;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SentFrame, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    EngineeringUnits, ErrorClass, ErrorCode, ObjectType, PropertyIdentifier, Segmentation,
    UnconfirmedServiceChoice,
};
use bacnet_types::primitives::{BACnetTimeStamp, ObjectIdentifier};
use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::hub::{Hub, Lease, WatchOptions};
use super::test_lab::{RP, RPM, SUBSCRIBE_COV, Silent, Unnamed, ai, oid};
use super::{Binding, Point, PointOptions, Watched};
use crate::DeviceAddress;
use crate::client::Client;
use crate::device::test_bus::failure::Failure;
use crate::limits::RequestLimits;

/// The network the devices are on.
const NETWORK: u16 = 5;

/// The routers there are to it. A device is behind one of them.
const ROUTERS: [[u8; 6]; 2] = [[10, 0, 0, 9, 0xBA, 0xC0], [10, 0, 0, 8, 0xBA, 0xC0]];

/// The one of [`ROUTERS`] that is `via`.
pub(super) fn router(via: usize) -> MacAddr {
    MacAddr::from_slice(&ROUTERS[via])
}

/// The devices from this number on are on the client's own network.
pub(super) const NEAR: u8 = 100;

/// The MAC there of device `n`.
fn near(n: u8) -> [u8; 6] {
    [10, 0, 0, n, 0xBA, 0xC0]
}

/// Where device `n` answers, from 1.
pub(super) fn station(n: u8) -> DeviceAddress {
    match n < NEAR {
        true => DeviceAddress::new(NETWORK, &[n]).unwrap(),
        false => DeviceAddress::local(&near(n)).unwrap(),
    }
}

/// AI `input` of device `n`.
pub(super) fn point(n: u8, input: u32) -> Point {
    Point {
        device: Binding::At(station(n)),
        object: ai(input),
        watched: Watched::Object,
    }
}

/// The same, by the instance [`Site::start`] gives the device as well.
pub(super) fn exactly(n: u8, input: u32) -> Point {
    let (address, instance) = (station(n), 2000 + u32::from(n));
    Point {
        device: Binding::Exactly { address, instance },
        ..point(n, input)
    }
}

/// How one device answers: at once, by default, for every Analog Input it is
/// asked for.
#[derive(Default)]
pub(super) struct Device {
    /// It answers nothing.
    pub(super) silent: bool,
    /// What it leaves unanswered otherwise.
    pub(super) loses: Silent,
    /// How it fails the question which instance it is.
    pub(super) unnamed: Unnamed,
    /// The Analog Inputs it doesn't have.
    pub(super) missing: Vec<u32>,
    /// It doesn't have the property that says when it restarted last.
    pub(super) timeless: bool,
    /// It fails so each ReadPropertyMultiple with more than so many octets of
    /// service data.
    pub(super) above: Option<(usize, Failure)>,
    /// It answers this late.
    pub(super) late: Duration,
    /// It refuses every subscription, but no cancel.
    pub(super) refuses_cov: bool,
    /// Its router, of [`ROUTERS`]: what comes to the other is lost.
    pub(super) via: usize,
    /// The subscriptions it was asked for and not to end: process and
    /// object, and when each ends.
    pub(super) held: BTreeMap<(u32, ObjectIdentifier), Instant>,
}

/// A confirmed request sent to a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Sent {
    pub(super) at: Instant,
    pub(super) to: u8,
    pub(super) service: u8,
    /// The router it was sent to, of [`ROUTERS`].
    pub(super) via: usize,
    /// It was left unanswered.
    pub(super) lost: bool,
}

/// The devices, by number, and what they were sent.
#[derive(Default)]
pub(super) struct Devices {
    pub(super) by: BTreeMap<u8, Device>,
    pub(super) sent: Vec<Sent>,
    /// When each subscription was asked for, the first time and at each
    /// renewal, and when it ends then: by the device and the process.
    pub(super) subscribed: BTreeMap<(u8, u32), Vec<(Instant, Instant)>>,
    /// The routers know no way to the network, and say so of each request.
    pub(super) cut: bool,
}

pub(super) struct Site {
    pub(super) hub: Hub<TestTransport>,
    pub(super) client: Client<TestTransport>,
    pub(super) devices: Arc<Mutex<Devices>>,
    inbox: mpsc::Sender<ReceivedNpdu>,
}

impl Site {
    /// Devices 1 to `devices` behind the router, all in the client's table.
    pub(super) async fn start(
        devices: u8,
        options: WatchOptions,
        requests: RequestSettings,
        limits: RequestLimits,
    ) -> Self {
        let devices: Vec<u8> = (1..=devices).collect();
        Self::start_with(&devices, options, requests, limits).await
    }

    /// The devices of these numbers, each where [`station`] says, all in the
    /// client's table.
    pub(super) async fn start_with(
        devices: &[u8],
        options: WatchOptions,
        requests: RequestSettings,
        limits: RequestLimits,
    ) -> Self {
        let state = Arc::new(Mutex::new(Devices::default()));
        let made = devices.iter().map(|n| (*n, Device::default()));
        state.locked().by = made.collect();
        let (inbox, inbound) = mpsc::channel(256);
        let played = Arc::clone(&state);
        let replies = inbox.clone();
        let transport = TestTransport::builder()
            .local_mac(&[10, 0, 0, 1, 0xBA, 0xC0])
            .inbound(inbound)
            .on_send(move |frame| {
                if let Some((late, reply)) = played.locked().answer(&frame) {
                    let replies = replies.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(late).await;
                        let _ = replies.send(reply).await;
                    });
                }
                async { Ok(()) }
            })
            .build();
        let config = ClientConfig {
            requests,
            ..ClientConfig::default()
        };
        let low = BACnetClient::start_with_options(config, transport, ClientOptions::default());
        let low = low.await.unwrap();
        for &n in devices {
            if n >= NEAR {
                low.add_device(2000 + u32::from(n), &near(n)).await.unwrap();
                continue;
            }
            let device = RoutedDeviceConfig {
                instance: 2000 + u32::from(n),
                router_mac: ROUTERS[0].to_vec(),
                remote_network: NETWORK,
                remote_mac: vec![n],
                max_apdu_length: 1476,
                segmentation_supported: Segmentation::NO_SEGMENTATION,
                max_segments_accepted: None,
            };
            low.add_routed_device(device).await.unwrap();
        }
        let client = Client::new(Arc::new(low), Arc::new(limits));
        let hub = Hub::new(client.clone(), options).unwrap();
        Self {
            hub,
            client,
            devices: state,
            inbox,
        }
    }

    /// Leases on AI 1 to `inputs` of device `n`.
    pub(super) fn watch(&self, n: u8, inputs: u32) -> Vec<Lease> {
        let points = (1..=inputs).map(|input| (point(n, input), PointOptions::default()));
        self.hub.watch_all(points.collect()).unwrap()
    }

    /// A lease on AI `input` of device `n`.
    pub(super) fn lease(&self, n: u8, input: u32) -> Lease {
        self.hub.watch(point(n, input)).unwrap()
    }

    /// Change how device `n` answers from here.
    pub(super) fn device(&self, n: u8, change: impl FnOnce(&mut Device)) {
        change(self.devices.locked().by.get_mut(&n).expect("a device"));
    }

    /// Device `n` announces itself, through its router.
    pub(super) async fn announce(&self, n: u8) {
        let mut apdu = BytesMut::from(&[0x10, UnconfirmedServiceChoice::I_AM.to_raw()][..]);
        IAmRequest {
            object_identifier: oid(ObjectType::DEVICE, 2000 + u32::from(n)),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            vendor_id: 42,
        }
        .encode(&mut apdu);
        let via = self.devices.locked().by[&n].via;
        let sent = self.inbox.send(from_station(n, via, apdu.freeze()));
        sent.await.expect("the client runs");
    }

    /// The client forgets every device, as it does 10 to 15 minutes after the
    /// last word of each.
    pub(super) async fn forget(&self) {
        self.client.low_level().clear_devices().await;
    }

    /// Whether the client knows a way to device `n`.
    pub(super) async fn knows(&self, n: u8) -> bool {
        let low = self.client.low_level();
        low.get_device_at(NETWORK, &[n]).await.is_some()
    }

    /// The subscriptions device `n` holds.
    pub(super) fn held(&self, n: u8) -> usize {
        let devices = self.devices.locked();
        let held = devices.by[&n].held.values();
        held.filter(|until| **until > Instant::now()).count()
    }

    /// What was sent at or after `from`.
    pub(super) fn sent(&self, from: Instant) -> Vec<Sent> {
        let devices = self.devices.locked();
        let sent = devices.sent.iter().filter(|sent| sent.at >= from);
        sent.copied().collect()
    }

    pub(super) async fn stop(self) {
        assert!(self.hub.shutdown(Duration::from_secs(600)).await);
        drop((self.hub, self.inbox));
        let low = self.client.into_low_level().expect("the hub let go of it");
        let low = Arc::try_unwrap(low).ok().expect("nobody else holds it");
        low.stop().await.unwrap();
    }
}

impl Devices {
    /// The answer to `frame`, and how late it goes.
    fn answer(&mut self, frame: &SentFrame) -> Option<(Duration, ReceivedNpdu)> {
        let npdu = frame.decode_npdu();
        let n = match npdu.destination {
            Some(to) => match to.mac_address.as_slice() {
                &[n] if to.network == NETWORK => n,
                _ => return None,
            },
            None => *self
                .by
                .keys()
                .find(|n| **n >= NEAR && near(**n) == frame.mac[..])?,
        };
        // An unsegmented confirmed request.
        let &[kind, _, invoke, service, ref data @ ..] = &npdu.payload[..] else {
            return None;
        };
        let device = self.by.get_mut(&n).filter(|_| kind >> 4 == 0)?;
        let via = match n < NEAR {
            true => ROUTERS.iter().position(|router| *router == frame.mac[..])?,
            false => device.via,
        };
        let lost =
            self.cut || device.silent || device.via != via || device.loses.takes(service, data);
        self.sent.push(Sent {
            at: Instant::now(),
            to: n,
            service,
            via,
            lost,
        });
        if self.cut {
            return Some((Duration::ZERO, no_way(via)));
        }
        if lost {
            return None;
        }
        let above = device
            .above
            .filter(|(most, _)| service == RPM && data.len() > *most);
        let failure = device.unnamed.fails(service, data);
        if let Some(failure) = failure.or(above.map(|(_, failure)| failure)) {
            let apdu = failure.apdu(invoke, service).into();
            return Some((device.late, from_station(n, via, apdu)));
        }
        let mut apdu = BytesMut::from(&[0x30, invoke, service][..]);
        let has = (n, &device.missing[..], !device.timeless);
        match service {
            RP => read(&mut apdu, has, data)?,
            RPM => read_multiple(&mut apdu, has, data)?,
            SUBSCRIBE_COV => {
                let asked = SubscribeCOVRequest::decode(data).ok()?;
                let refused = device.refuses_cov && !asked.is_cancellation();
                let key = (
                    asked.subscriber_process_identifier,
                    asked.monitored_object_identifier,
                );
                if refused {
                    let (class, code) = (ErrorClass::SERVICES, ErrorCode::OTHER);
                    refuse(&mut apdu, class, code);
                } else {
                    match asked.is_cancellation() {
                        true => device.held.remove(&key),
                        false => {
                            let lifetime = asked.lifetime.expect("a hub's ends");
                            let until = Instant::now() + Duration::from_secs(lifetime.into());
                            self.subscribed
                                .entry((n, key.0))
                                .or_default()
                                .push((Instant::now(), until));
                            device.held.insert(key, until)
                        }
                    };
                    apdu = BytesMut::from(&[0x20, invoke, service][..]);
                }
            }
            // UNRECOGNIZED_SERVICE.
            _ => apdu = BytesMut::from(&[0x60, invoke, 9][..]),
        }
        Some((device.late, from_station(n, via, apdu.freeze())))
    }
}

/// One datagram from its router that carries `apdu` from device `n`, or from
/// itself if it is on the client's network.
fn from_station(n: u8, via: usize, apdu: Bytes) -> ReceivedNpdu {
    if n >= NEAR {
        let npdu = Npdu {
            payload: apdu,
            ..Npdu::default()
        };
        return from(MacAddr::from_slice(&near(n)), &npdu);
    }
    let npdu = Npdu {
        source: Some(NpduAddress {
            network: NETWORK,
            mac_address: MacAddr::from_slice(&[n]),
        }),
        payload: apdu,
        ..Npdu::default()
    };
    from_router(via, &npdu)
}

/// The refusal of a router that knows no way to the network.
fn no_way(via: usize) -> ReceivedNpdu {
    let [high, low] = NETWORK.to_be_bytes();
    let npdu = Npdu {
        message_type: Some(NetworkMessageType::REJECT_MESSAGE_TO_NETWORK),
        payload: Bytes::copy_from_slice(&[1, high, low]),
        ..Npdu::default()
    };
    from_router(via, &npdu)
}

fn from_router(via: usize, npdu: &Npdu) -> ReceivedNpdu {
    from(router(via), npdu)
}

fn from(mac: MacAddr, npdu: &Npdu) -> ReceivedNpdu {
    let mut buf = BytesMut::new();
    encode_npdu(&mut buf, npdu).unwrap();
    ReceivedNpdu::unverified(buf.freeze(), mac, false, Vec::new(), None)
}

/// A device's number, the Analog Inputs that it lacks, and whether it says
/// when it restarted last.
type Has<'a> = (u8, &'a [u32], bool);

/// The value of `property` of `object` in the device that `has` so much, and
/// the object as it names it, or its refusal.
fn value(
    (n, missing, timed): Has<'_>,
    object: ObjectIdentifier,
    property: PropertyIdentifier,
) -> (ObjectIdentifier, Result<BytesMut, (ErrorClass, ErrorCode)>) {
    let mut value = BytesMut::new();
    let is_input = object.object_type() == ObjectType::ANALOG_INPUT;
    if is_input && missing.contains(&object.instance_number()) {
        let refusal = (ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT);
        return (object, Err(refusal));
    }
    let own = oid(ObjectType::DEVICE, 2000 + u32::from(n));
    let named = match object.object_type() == ObjectType::DEVICE {
        true if object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE => own,
        _ => object,
    };
    match property {
        PropertyIdentifier::OBJECT_IDENTIFIER => {
            primitives::encode_app_object_id(&mut value, &named);
        }
        PropertyIdentifier::OBJECT_NAME => {
            let name = format!("{n} {}", named.instance_number());
            primitives::encode_app_character_string(&mut value, &name).unwrap();
        }
        PropertyIdentifier::PRESENT_VALUE => primitives::encode_app_real(&mut value, 10.0),
        PropertyIdentifier::STATUS_FLAGS => primitives::encode_app_bit_string(&mut value, 4, &[0]),
        PropertyIdentifier::UNITS => {
            primitives::encode_app_enumerated(&mut value, EngineeringUnits::PERCENT.to_raw());
        }
        PropertyIdentifier::TIME_OF_DEVICE_RESTART if timed => {
            let once = BACnetTimeStamp::SequenceNumber(1);
            primitives::encode_timestamp_choice(&mut value, &once).unwrap();
        }
        _ => {
            let refusal = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
            return (named, Err(refusal));
        }
    }
    (named, Ok(value))
}

/// Make `apdu`, the start of an answer, an Error.
fn refuse(apdu: &mut BytesMut, class: ErrorClass, code: ErrorCode) {
    apdu[0] = 0x50;
    primitives::encode_app_enumerated(apdu, class.to_raw().into());
    primitives::encode_app_enumerated(apdu, code.to_raw().into());
}

fn read(apdu: &mut BytesMut, has: Has<'_>, data: &[u8]) -> Option<()> {
    let asked = ReadPropertyRequest::decode(data).ok()?;
    match value(has, asked.object_identifier, asked.property_identifier) {
        (object_identifier, Ok(value)) => ReadPropertyACK {
            object_identifier,
            property_identifier: asked.property_identifier,
            property_array_index: asked.property_array_index,
            property_value: value.to_vec(),
        }
        .encode(apdu)
        .ok(),
        (_, Err((class, code))) => {
            refuse(apdu, class, code);
            Some(())
        }
    }
}

fn read_multiple(apdu: &mut BytesMut, has: Has<'_>, data: &[u8]) -> Option<()> {
    let asked = ReadPropertyMultipleRequest::decode(data).ok()?;
    let specs = asked.list_of_read_access_specs.into_iter();
    let results = specs.map(|spec| {
        let mut object_identifier = spec.object_identifier;
        let references = spec.list_of_property_references.iter();
        let results = references.map(|reference| {
            let property = reference.property_identifier;
            let (named, value) = value(has, spec.object_identifier, property);
            object_identifier = named;
            ReadResultElement {
                property_identifier: property,
                property_array_index: reference.property_array_index,
                error: value.as_ref().err().copied(),
                property_value: value.ok().map(BytesMut::freeze),
            }
        });
        let list_of_results = results.collect();
        ReadAccessResult {
            object_identifier,
            list_of_results,
        }
    });
    ReadPropertyMultipleACK {
        list_of_read_access_results: results.collect(),
    }
    .encode(apdu)
    .ok()
}
