//! One address at which a test puts one device after another (#3234), each
//! played by the client's link itself. Every value says which device gave it,
//! so a test can tell another device's whatever way it came.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_client::client::{BACnetClient, ClientConfig, ClientOptions};
use bacnet_encoding::apdu::{Apdu, UnconfirmedRequest, encode_apdu};
use bacnet_encoding::primitives;
use bacnet_services::cov::{CovNotificationRequest, SubscribeCOVRequest};
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_services::who_is::IAmRequest;
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SentFrame, TestTransport};
use bacnet_types::MacAddr;
use bacnet_types::constructed::BACnetPropertyValue;
use bacnet_types::enums::{
    ErrorClass, ErrorCode, ObjectType, PropertyIdentifier, Segmentation, UnconfirmedServiceChoice,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::request_settings::RequestSettings;
use bacnet_types::sync::MutexExt;
use bytes::{Bytes, BytesMut};
use tokio::sync::mpsc;
use tokio::time::Instant;

use super::super::hub::{Hub, Lease, Phase, Snapshot, WatchOptions};
use super::super::test_lab::{RP, RPM, SUBSCRIBE_COV, oid};
use super::super::{Binding, Point, PointOptions, Watched, Why};
use crate::DeviceAddress;
use crate::client::Client;
use crate::device::test_bus::failure::Failure;
use crate::format::RawRow;
use crate::limits::RequestLimits;

/// The instance the points name, the right device's.
pub(super) const N: u32 = 700;
/// Another device's.
pub(super) const OTHER: u32 = 800;

const MAC: [u8; 1] = [2];

/// The address everything happens at.
pub(super) fn here() -> DeviceAddress {
    DeviceAddress::local(&MAC).unwrap()
}

/// How a device answers a ReadPropertyMultiple.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Rpm {
    Takes,
    /// Rejects the service.
    Refuses,
    /// Fails one that asks for an object it doesn't have as a whole.
    AllOrNothing,
}

/// How it answers a subscription, or its renewal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Cov {
    Takes,
    /// It doesn't have the service.
    Refuses,
    /// It has no room for one more.
    Full,
}

/// One device, that answers all it has at once.
#[derive(Debug, Clone)]
pub(super) struct Unit {
    /// Its number on the bench, in every value it gives.
    mark: u32,
    pub(super) instance: u32,
    /// The Device objects it answers for besides its own, as a gateway.
    pub(super) also: BTreeSet<u32>,
    /// It refuses the wildcard instance.
    pub(super) unnamed: bool,
    /// It answers the read of any Device object with an error that may pass.
    pub(super) unclear: bool,
    /// The instance its notifications name.
    pub(super) sender: u32,
    pub(super) rpm: Rpm,
    /// An answer for more properties than so many is too large, and it says
    /// so, or leaves the request unanswered.
    pub(super) most: usize,
    pub(super) drops: bool,
    pub(super) cov: Cov,
    /// It sends a notification after each subscription.
    pub(super) notifies: bool,
    /// The Analog Inputs that answer nothing, and those it doesn't have.
    pub(super) silent: BTreeSet<u32>,
    pub(super) missing: BTreeSet<u32>,
    /// Its values never change.
    pub(super) steady: bool,
    /// When it last restarted, as it says, if it has that property.
    pub(super) restarted: Option<u8>,
}

impl Unit {
    pub(super) fn new(instance: u32) -> Self {
        Self {
            mark: 0,
            instance,
            also: BTreeSet::new(),
            unnamed: false,
            unclear: false,
            sender: instance,
            rpm: Rpm::Takes,
            most: usize::MAX,
            drops: false,
            cov: Cov::Takes,
            notifies: true,
            silent: BTreeSet::new(),
            missing: BTreeSet::new(),
            steady: false,
            restarted: None,
        }
    }

    pub(super) fn with(mut self, change: impl FnOnce(&mut Self)) -> Self {
        change(&mut self);
        self
    }
}

/// What a request asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Asks {
    /// The Object_Identifier of this instance's Device object, by
    /// ReadProperty.
    Proof(u32),
    /// The same of the wildcard instance.
    Wildcard,
    /// A property, by ReadProperty.
    Value(ObjectIdentifier, PropertyIdentifier),
    /// By ReadPropertyMultiple: the instance of the proof in front, and the
    /// objects after it, with how many properties of each.
    Batch(Option<u32>, Vec<(ObjectIdentifier, usize)>),
    /// A subscription, or its renewal, of this process.
    Subscribe(u32),
    Cancel(u32),
}

impl Asks {
    /// Whether it asks for any value of a point.
    pub(super) fn reads(&self) -> bool {
        match self {
            Self::Value(..) => true,
            Self::Batch(_, objects) => !objects.is_empty(),
            _ => false,
        }
    }

    /// Whether it asks for the proof and nothing else.
    pub(super) fn proves(&self) -> bool {
        match self {
            Self::Proof(_) => true,
            Self::Batch(Some(_), objects) => objects.is_empty(),
            _ => false,
        }
    }
}

/// A request as it went.
#[derive(Debug, Clone)]
pub(super) struct Went {
    pub(super) at: Instant,
    /// The instance of the device that was there.
    pub(super) to: Option<u32>,
    pub(super) asks: Asks,
    /// Nothing answered it.
    pub(super) lost: bool,
    /// When its answer came here, if one did.
    pub(super) answered: Option<Instant>,
    /// What that says of the instance [`N`], if it was asked for the proof:
    /// that it is there, or not; nothing if it doesn't say.
    pub(super) proof: Option<bool>,
    /// The device took the subscription this is.
    pub(super) accepted: bool,
}

/// What becomes of the request a [`Meets`] looks at.
#[derive(Debug, Default)]
pub(super) struct Turn {
    /// Its answer takes so long.
    pub(super) late: Duration,
    /// The device fails it as a whole.
    pub(super) fails: Option<Failure>,
    /// The notifications that follow it are lost.
    pub(super) deaf: bool,
    /// The client can't send it.
    pub(super) unsent: bool,
}

/// What a test has a request meet, before the device there gets it.
type Meets = Box<dyn FnMut(&mut World, &Asks) -> bool + Send>;

/// The address, and who is there.
#[derive(Default)]
pub(super) struct World {
    pub(super) units: Vec<Unit>,
    /// The device there, of `units`.
    pub(super) there: Option<usize>,
    pub(super) sent: Vec<Went>,
    /// What each unit holds: process, object, and until when.
    pub(super) held: BTreeMap<(usize, u32), (ObjectIdentifier, Instant)>,
    /// Counts up with every value given, which has it.
    count: u32,
    /// The notifications to send.
    notes: VecDeque<Bytes>,
    /// What becomes of the request that is met.
    pub(super) turn: Turn,
    /// Another device than that of [`N`] answered a ReadProperty for a value,
    /// and no proof since. Were that one back now, nothing would show it: the
    /// limit of ReadProperty.
    pub(super) unseen: bool,
}

impl World {
    /// Put the device of `instance` there, or none.
    pub(super) fn put(&mut self, instance: Option<u32>) {
        self.there = instance.map(|instance| {
            let mut units = self.units.iter();
            units.position(|unit| unit.instance == instance).unwrap()
        });
    }

    pub(super) fn unit(&mut self, instance: u32) -> &mut Unit {
        let mut units = self.units.iter_mut();
        units.find(|unit| unit.instance == instance).unwrap()
    }

    /// Whether a device is there that `is` so.
    pub(super) fn there_is(&self, is: impl Fn(&Unit) -> bool) -> bool {
        self.there.is_some_and(|there| is(&self.units[there]))
    }

    /// Have the device there send a notification for each subscription it
    /// holds.
    pub(super) fn notify(&mut self) {
        let Some(there) = self.there else { return };
        let now = Instant::now();
        let held = self.held.iter();
        let held = held.filter(|((unit, _), (_, until))| *unit == there && *until > now);
        let held: Vec<_> = held
            .map(|((_, process), (object, _))| (*process, *object))
            .collect();
        for (process, object) in held {
            self.note(there, process, object);
        }
    }

    /// The next value `unit` gives.
    fn next(&mut self, unit: &Unit) -> f32 {
        self.count += u32::from(!unit.steady);
        mark(unit.mark, self.count)
    }

    fn note(&mut self, from: usize, process: u32, object: ObjectIdentifier) {
        let unit = self.units[from].clone();
        let value = self.next(&unit);
        let mut encoded = BytesMut::new();
        primitives::encode_app_real(&mut encoded, value);
        let mut service = BytesMut::new();
        CovNotificationRequest {
            subscriber_process_identifier: process,
            initiating_device_identifier: oid(ObjectType::DEVICE, self.units[from].sender),
            monitored_object_identifier: object,
            time_remaining: 300,
            list_of_values: vec![BACnetPropertyValue {
                property_identifier: PropertyIdentifier::PRESENT_VALUE,
                property_array_index: None,
                value: encoded.to_vec(),
                priority: None,
            }],
        }
        .encode(&mut service)
        .unwrap();
        let apdu = Apdu::UnconfirmedRequest(UnconfirmedRequest {
            service_choice: UnconfirmedServiceChoice::UNCONFIRMED_COV_NOTIFICATION,
            service_request: service.freeze(),
        });
        let mut npdu = BytesMut::from(&[1u8, 0][..]);
        encode_apdu(&mut npdu, &apdu).unwrap();
        self.notes.push_back(npdu.freeze());
    }

    /// The answer of the device there to a request.
    fn answer(&mut self, meets: &mut Option<Meets>, apdu: &[u8]) -> Option<Bytes> {
        let &[kind, _, invoke, service, ref data @ ..] = apdu else {
            return None;
        };
        if kind >> 4 != 0 {
            return None;
        }
        let asks = asks(service, data);
        self.turn = Turn::default();
        let goes = meets.as_mut().is_none_or(|meets| meets(self, &asks));
        let there = self.there;
        let at = Instant::now();
        let to = there.map(|there| self.units[there].instance);
        let answer = there.filter(|_| goes);
        let answer = answer.and_then(|there| match self.turn.fails {
            Some(failure) => Some(Bytes::from(failure.apdu(invoke, service))),
            None => self.reply(there, (invoke, service), &asks, data),
        });
        let lost = answer.is_none();
        // A simple acknowledgement.
        let accepted = answer.as_ref().is_some_and(|apdu| apdu[0] == 0x20);
        if self.turn.deaf {
            self.notes.clear();
        }
        let proof = there.filter(|_| self.turn.fails.is_none() && !lost);
        let proof = proof.and_then(|there| self.says(there, &asks));
        if self.turn.late < Duration::from_secs(1) && !lost && to != Some(N) {
            self.unseen |= matches!(asks, Asks::Value(..));
            self.unseen &= proof.is_none();
        }
        self.sent.push(Went {
            at,
            to,
            asks,
            lost,
            answered: (!lost).then(|| at + self.turn.late),
            proof,
            accepted,
        });
        answer
    }

    /// What the answer of the unit `there` to `asks` says of the instance
    /// [`N`].
    fn says(&self, there: usize, asks: &Asks) -> Option<bool> {
        let unit = &self.units[there];
        let device = oid(ObjectType::DEVICE, N);
        let whole = match asks {
            Asks::Proof(N) => false,
            Asks::Batch(Some(N), objects) => {
                let asked = objects.iter().map(|(_, count)| count).sum::<usize>() + 1;
                let unknown = unit.rpm == Rpm::AllOrNothing && !has(unit, device);
                unit.rpm == Rpm::Refuses || asked > unit.most || unknown
            }
            _ => return None,
        };
        (!whole && !unit.unclear).then(|| has(unit, device))
    }

    fn reply(
        &mut self,
        there: usize,
        (invoke, service): (u8, u8),
        asks: &Asks,
        data: &[u8],
    ) -> Option<Bytes> {
        let unit = self.units[there].clone();
        let mut apdu = BytesMut::from(&[0x30, invoke, service][..]);
        match asks {
            Asks::Batch(..) => match unit.rpm {
                Rpm::Refuses => apdu = BytesMut::from(&[0x60, invoke, 9][..]),
                rpm => {
                    let asked = ReadPropertyMultipleRequest::decode(data).unwrap();
                    let specs = &asked.list_of_read_access_specs;
                    let properties = |spec: &bacnet_types::constructed::ReadAccessSpecification| {
                        spec.list_of_property_references.len()
                    };
                    let objects = specs.iter().map(|spec| spec.object_identifier);
                    let mut objects = objects.collect::<Vec<_>>().into_iter();
                    if objects.any(|object| self.mute(&unit, object)) {
                        return None;
                    }
                    let mut unknown = specs.iter();
                    let unknown = unknown.any(|spec| !has(&unit, spec.object_identifier));
                    if rpm == Rpm::AllOrNothing && unknown {
                        refuse(&mut apdu, (ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT));
                    } else if specs.iter().map(properties).sum::<usize>() > unit.most {
                        if unit.drops {
                            return None;
                        }
                        // BUFFER_OVERFLOW.
                        apdu = BytesMut::from(&[0x71, invoke, 1][..]);
                    } else {
                        self.read_multiple(&unit, &asked, &mut apdu);
                    }
                }
            },
            Asks::Proof(_) | Asks::Wildcard | Asks::Value(..) => {
                let asked = ReadPropertyRequest::decode(data).unwrap();
                let object = asked.object_identifier;
                if self.mute(&unit, object) {
                    return None;
                }
                match self.value(&unit, object, asked.property_identifier) {
                    (object_identifier, Ok(value)) => ReadPropertyACK {
                        object_identifier,
                        property_identifier: asked.property_identifier,
                        property_array_index: asked.property_array_index,
                        property_value: value.to_vec(),
                    }
                    .encode(&mut apdu)
                    .unwrap(),
                    (_, Err(error)) => refuse(&mut apdu, error),
                }
            }
            Asks::Subscribe(process) => {
                let asked = SubscribeCOVRequest::decode(data).unwrap();
                let object = asked.monitored_object_identifier;
                match unit.cov {
                    Cov::Takes => {
                        let lifetime = asked.lifetime.expect("a hub's ends");
                        let until = Instant::now() + Duration::from_secs(lifetime.into());
                        self.held.insert((there, *process), (object, until));
                        if unit.notifies {
                            self.note(there, *process, object);
                        }
                        apdu = BytesMut::from(&[0x20, invoke, service][..]);
                    }
                    // UNRECOGNIZED_SERVICE.
                    Cov::Refuses => apdu = BytesMut::from(&[0x60, invoke, 9][..]),
                    Cov::Full => refuse(
                        &mut apdu,
                        (
                            ErrorClass::RESOURCES,
                            ErrorCode::NO_SPACE_TO_ADD_LIST_ELEMENT,
                        ),
                    ),
                }
            }
            Asks::Cancel(process) => {
                self.held.remove(&(there, *process));
                apdu = BytesMut::from(&[0x20, invoke, service][..]);
            }
        }
        Some(apdu.freeze())
    }

    fn mute(&self, unit: &Unit, object: ObjectIdentifier) -> bool {
        object.object_type() == ObjectType::ANALOG_INPUT
            && unit.silent.contains(&object.instance_number())
    }

    fn read_multiple(
        &mut self,
        unit: &Unit,
        asked: &ReadPropertyMultipleRequest,
        apdu: &mut BytesMut,
    ) {
        let specs = asked.list_of_read_access_specs.iter();
        let results = specs.map(|spec| {
            let mut object_identifier = spec.object_identifier;
            let references = spec.list_of_property_references.iter();
            let list_of_results = references.map(|reference| {
                let property = reference.property_identifier;
                let (named, value) = self.value(unit, spec.object_identifier, property);
                object_identifier = named;
                ReadResultElement {
                    property_identifier: property,
                    property_array_index: reference.property_array_index,
                    error: value.as_ref().err().copied(),
                    property_value: value.ok().map(BytesMut::freeze),
                }
            });
            let list_of_results = list_of_results.collect();
            ReadAccessResult {
                object_identifier,
                list_of_results,
            }
        });
        ReadPropertyMultipleACK {
            list_of_read_access_results: results.collect(),
        }
        .encode(apdu)
        .unwrap();
    }

    /// What `unit` answers for `property` of `object`, and the object as it
    /// names it.
    fn value(
        &mut self,
        unit: &Unit,
        object: ObjectIdentifier,
        property: PropertyIdentifier,
    ) -> (ObjectIdentifier, Result<BytesMut, (ErrorClass, ErrorCode)>) {
        let is_device = object.object_type() == ObjectType::DEVICE;
        if is_device && unit.unclear {
            return (object, Err((ErrorClass::DEVICE, ErrorCode::OTHER)));
        }
        if !has(unit, object) {
            return (object, Err((ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT)));
        }
        let wildcard = object.instance_number() == ObjectIdentifier::WILDCARD_INSTANCE;
        let named = match is_device && wildcard {
            true => oid(ObjectType::DEVICE, unit.instance),
            false => object,
        };
        let mut value = BytesMut::new();
        match property {
            PropertyIdentifier::OBJECT_IDENTIFIER => {
                primitives::encode_app_object_id(&mut value, &named);
            }
            PropertyIdentifier::PRESENT_VALUE => {
                primitives::encode_app_real(&mut value, self.next(unit));
            }
            PropertyIdentifier::TIME_OF_DEVICE_RESTART if unit.restarted.is_some() => {
                let at = unit.restarted.unwrap();
                primitives::encode_app_unsigned(&mut value, at.into());
            }
            PropertyIdentifier::STATUS_FLAGS => {
                primitives::encode_app_bit_string(&mut value, 4, &[0]);
            }
            PropertyIdentifier::UNITS => {
                primitives::encode_app_enumerated(&mut value, unit.mark);
            }
            PropertyIdentifier::OBJECT_NAME
            | PropertyIdentifier::ACTIVE_TEXT
            | PropertyIdentifier::INACTIVE_TEXT => {
                let text = format!("unit {}", unit.mark);
                primitives::encode_app_character_string(&mut value, &text).unwrap();
            }
            _ => {
                let refusal = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
                return (named, Err(refusal));
            }
        }
        (named, Ok(value))
    }
}

/// Whether `unit` has `object`.
fn has(unit: &Unit, object: ObjectIdentifier) -> bool {
    let instance = object.instance_number();
    match object.object_type() {
        ObjectType::DEVICE if instance == ObjectIdentifier::WILDCARD_INSTANCE => !unit.unnamed,
        ObjectType::DEVICE => instance == unit.instance || unit.also.contains(&instance),
        ObjectType::ANALOG_INPUT => !unit.missing.contains(&instance),
        _ => true,
    }
}

/// The `count`th value given, by the unit of that mark.
#[allow(clippy::cast_precision_loss, reason = "far below 2^24")]
fn mark(mark: u32, count: u32) -> f32 {
    (mark * 1_000_000 + count) as f32
}

/// The mark of the unit that gave `row`, if its value has one.
fn marked((property, value): &RawRow) -> Option<u32> {
    let value = value.as_ref().ok()?;
    match *property {
        PropertyIdentifier::PRESENT_VALUE => {
            let value = f32::from_be_bytes(value[1..5].try_into().unwrap());
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            Some(value as u32 / 1_000_000)
        }
        PropertyIdentifier::UNITS => Some(u32::from(*value.last()?)),
        PropertyIdentifier::OBJECT_NAME
        | PropertyIdentifier::ACTIVE_TEXT
        | PropertyIdentifier::INACTIVE_TEXT => Some(u32::from(value.last()? - b'0')),
        _ => None,
    }
}

fn refuse(apdu: &mut BytesMut, (class, code): (ErrorClass, ErrorCode)) {
    apdu[0] = 0x50;
    primitives::encode_app_enumerated(apdu, class.to_raw().into());
    primitives::encode_app_enumerated(apdu, code.to_raw().into());
}

/// What a request of `service` with `data` asks for.
fn asks(service: u8, data: &[u8]) -> Asks {
    match service {
        RP => {
            let asked = ReadPropertyRequest::decode(data).unwrap();
            let (object, property) = (asked.object_identifier, asked.property_identifier);
            match instance_of(object).filter(|_| property == PropertyIdentifier::OBJECT_IDENTIFIER)
            {
                Some(ObjectIdentifier::WILDCARD_INSTANCE) => Asks::Wildcard,
                Some(instance) => Asks::Proof(instance),
                None => Asks::Value(object, property),
            }
        }
        RPM => {
            let asked = ReadPropertyMultipleRequest::decode(data).unwrap();
            let mut specs = asked.list_of_read_access_specs.iter().peekable();
            let proof = specs.next_if(|spec| {
                let references = &spec.list_of_property_references;
                let own =
                    references[0].property_identifier == PropertyIdentifier::OBJECT_IDENTIFIER;
                instance_of(spec.object_identifier).is_some() && own && references.len() == 1
            });
            let properties = specs.map(|spec| {
                let properties = spec.list_of_property_references.len();
                (spec.object_identifier, properties)
            });
            let proof = proof.and_then(|spec| instance_of(spec.object_identifier));
            Asks::Batch(proof, properties.collect())
        }
        SUBSCRIBE_COV => {
            let asked = SubscribeCOVRequest::decode(data).unwrap();
            let process = asked.subscriber_process_identifier;
            match asked.is_cancellation() {
                true => Asks::Cancel(process),
                false => Asks::Subscribe(process),
            }
        }
        _ => panic!("no hub sends service {service}"),
    }
}

/// The instance of `object`, if that is a Device object.
fn instance_of(object: ObjectIdentifier) -> Option<u32> {
    let is_device = object.object_type() == ObjectType::DEVICE;
    is_device.then(|| object.instance_number())
}

/// AI `input` of device `N` at the address.
pub(super) fn point(input: u32) -> Point {
    point_of(Some(N), oid(ObjectType::ANALOG_INPUT, input))
}

/// `object` at the address, of the device of `instance`, or of none named.
pub(super) fn point_of(instance: Option<u32>, object: ObjectIdentifier) -> Point {
    let address = here();
    Point {
        device: match instance {
            Some(instance) => Binding::Exactly { address, instance },
            None => Binding::At(address),
        },
        object,
        watched: Watched::Object,
    }
}

pub(super) struct Bench {
    pub(super) hub: Hub<TestTransport>,
    pub(super) client: Client<TestTransport>,
    world: Arc<Mutex<World>>,
    meets: Arc<Mutex<Option<Meets>>>,
    inbox: mpsc::Sender<ReceivedNpdu>,
}

impl Bench {
    /// `units` are the devices of the bench, the first of which is there. The
    /// client's table names the address `said`, if anything. Requests are sent
    /// once, and each has a second.
    pub(super) async fn start(units: Vec<Unit>, said: Option<u32>, options: WatchOptions) -> Self {
        let mut world = World {
            units,
            there: Some(0),
            ..World::default()
        };
        for (mark, unit) in (1..).zip(&mut world.units) {
            unit.mark = mark;
        }
        let world = Arc::new(Mutex::new(world));
        let meets: Arc<Mutex<Option<Meets>>> = Arc::default();
        let (inbox, inbound) = mpsc::channel(1024);
        let (played, met, replies) = (Arc::clone(&world), Arc::clone(&meets), inbox.clone());
        let transport = TestTransport::builder()
            .local_mac(&[1])
            .inbound(inbound)
            .on_send(move |frame: SentFrame| {
                let npdu = frame.decode_npdu();
                let mut sent = Ok(());
                if frame.mac[..] == MAC {
                    let mut world = played.locked();
                    let answer = world.answer(&mut met.locked(), &npdu.payload);
                    let answer = answer.map(|apdu| {
                        let mut npdu = BytesMut::from(&[1u8, 0][..]);
                        npdu.extend_from_slice(&apdu);
                        npdu.freeze()
                    });
                    if world.turn.unsent {
                        sent = Err(Error::unsupported("nothing goes"));
                    }
                    let late = world.turn.late;
                    let all: Vec<Bytes> = answer.into_iter().chain(world.notes.drain(..)).collect();
                    let replies = replies.clone();
                    let send = move || {
                        for npdu in all {
                            // The hub may be gone by then.
                            let _ = replies.try_send(from_here(npdu));
                        }
                    };
                    if late.is_zero() {
                        send();
                    } else {
                        tokio::spawn(async move {
                            tokio::time::sleep(late).await;
                            send();
                        });
                    }
                }
                async move { sent }
            })
            .build();
        let requests = RequestSettings::new()
            .with_apdu_timeout(Duration::from_secs(1))
            .with_apdu_retries(0);
        let config = ClientConfig {
            requests,
            ..ClientConfig::default()
        };
        let low = BACnetClient::start_with_options(config, transport, ClientOptions::default());
        let low = low.await.unwrap();
        if let Some(said) = said {
            low.add_device(said, &MAC).await.unwrap();
        }
        let client = Client::new(Arc::new(low), Arc::new(RequestLimits::new(0)));
        let hub = Hub::new(client.clone(), options).unwrap();
        Self {
            hub,
            client,
            world,
            meets,
            inbox,
        }
    }

    /// Change who is there, or look.
    pub(super) fn world<R>(&self, change: impl FnOnce(&mut World) -> R) -> R {
        change(&mut self.world.locked())
    }

    /// Every request from here meets `meets` first, which may change who is
    /// there; one it refuses is lost.
    pub(super) fn meets(&self, meets: impl FnMut(&mut World, &Asks) -> bool + Send + 'static) {
        *self.meets.locked() = Some(Box::new(meets));
    }

    /// Leases on AI 1 to `inputs`, by the instance `N`.
    pub(super) fn watch(&self, inputs: u32) -> Vec<Lease> {
        let points = (1..=inputs).map(|input| (point(input), PointOptions::default()));
        self.hub.watch_all(points.collect()).unwrap()
    }

    /// The device there sends its notifications.
    pub(super) fn notify(&self) {
        let notes: Vec<Bytes> = self.world(|world| {
            world.notify();
            world.notes.drain(..).collect()
        });
        for npdu in notes {
            self.inbox.try_send(from_here(npdu)).unwrap();
        }
    }

    /// Device `instance` announces itself at the address.
    pub(super) fn announce(&self, instance: u32) {
        let mut npdu = BytesMut::from(&[1u8, 0, 0x10][..]);
        npdu.extend_from_slice(&[UnconfirmedServiceChoice::I_AM.to_raw()]);
        IAmRequest {
            object_identifier: oid(ObjectType::DEVICE, instance),
            max_apdu_length: 1476,
            segmentation_supported: Segmentation::NO_SEGMENTATION,
            vendor_id: 42,
        }
        .encode(&mut npdu);
        self.inbox.try_send(from_here(npdu.freeze())).unwrap();
    }

    /// The requests at or after `from`.
    pub(super) fn sent(&self, from: Instant) -> Vec<Went> {
        self.world(|world| {
            let sent = world.sent.iter().filter(|went| went.at >= from);
            sent.cloned().collect()
        })
    }

    /// What those asked for.
    pub(super) fn asked(&self, from: Instant) -> Vec<Asks> {
        self.sent(from).into_iter().map(|went| went.asks).collect()
    }

    /// How many of those `are` so.
    pub(super) fn count(&self, from: Instant, are: impl Fn(&Asks) -> bool) -> usize {
        self.asked(from).iter().filter(|asks| are(asks)).count()
    }

    pub(super) async fn stop(self) {
        assert!(self.hub.shutdown(Duration::from_secs(600)).await);
        drop((self.hub, self.inbox));
        let low = self.client.into_low_level().expect("the hub let go of it");
        let low = Arc::try_unwrap(low).ok().expect("nobody else holds it");
        low.stop().await.unwrap();
    }
}

fn from_here(npdu: Bytes) -> ReceivedNpdu {
    ReceivedNpdu::unverified(npdu, MacAddr::from_slice(&MAC), false, Vec::new(), None)
}

/// The marks of the units whose values `rows` hold.
pub(super) fn marks(rows: &[RawRow]) -> BTreeSet<u32> {
    rows.iter().filter_map(marked).collect()
}

/// Whether `lease` has a value of the first unit's, and none of another's.
pub(super) fn is_live(lease: &Lease) -> bool {
    let snapshot = lease.snapshot();
    snapshot.state == Phase::Live && marks(&snapshot.rows) == BTreeSet::from([1])
}

/// The point is given up for another device, which names itself `found`: it
/// is unreachable and has no value.
pub(super) fn is_replaced(snapshot: &Snapshot, found: Option<u32>) -> bool {
    let why = Why::Replaced { watched: N, found };
    snapshot.why == Some(why)
        && snapshot.state == Phase::Unreachable
        && marks(&snapshot.rows).is_empty()
}

/// Let `seconds` of paused time go by.
pub(super) async fn after(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}
