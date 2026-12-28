//! Runs our client, alone and in a node, against the example server of the C
//! bacnet-stack, and checks each exchange datagram by datagram (#3263).
//!
//! `run.sh` beside this file builds and starts that server, then this. Not
//! by hand: `probe <the server's UDP port on 127.0.0.1> <its Device instance>`.
//!
//! It prints one line for each case, and exits with status 1 when one fails.
#![forbid(unsafe_code)]
#![allow(clippy::print_stdout, clippy::print_stderr)] // the lines are what it is for

mod exchange;
mod relay;

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bacnet_client::client::{BACnetClient, CovEvent, CovNotificationDelivery};
use bacnet_encoding::primitives::{decode_application_value, encode_app_real};
use bacnet_endpoint::link::BipLink;
use bacnet_endpoint::{DeviceIdentity, Node, read_only_server};
use bacnet_objects::points::{DeviceInfo, PointList, build_database};
use bacnet_transport::bip::BipTransport;
use bacnet_transport::bvll::encode_bip_mac;
use bacnet_types::constructed::{PropertyReference, ReadAccessSpecification};
use bacnet_types::enums::{ConfirmedServiceChoice, ObjectType, PropertyIdentifier};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bytes::BytesMut;
use tokio::sync::broadcast;

use exchange::{SegmentedRead, acknowledged_notifications, segmented_read};
use relay::Relay;

type Fault = Box<dyn std::error::Error>;
type Client = BACnetClient<BipTransport>;

/// How long a read may take. The peer sends a segment again after 5 seconds, so
/// an acknowledgement just before that shows in the time only.
const TIMELY: Duration = Duration::from_secs(2);
/// How long a notification may take. The server goes through its subscriptions
/// a millisecond each, which takes it about half a second, so this is ample.
const NOTIFIED: Duration = Duration::from_secs(5);
/// Our subscriber process identifier.
const PROCESS: u32 = 7;
/// The properties a ReadPropertyMultiple asks of each object.
const ASKED: [PropertyIdentifier; 2] = [
    PropertyIdentifier::PRESENT_VALUE,
    PropertyIdentifier::OBJECT_NAME,
];

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(0) => ExitCode::SUCCESS,
        Ok(failed) => {
            eprintln!("{failed} cases failed");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Runs every case, and says how many failed.
async fn run() -> Result<usize, Fault> {
    let mut args = std::env::args().skip(1);
    let (Some(port), Some(device), None) = (args.next(), args.next(), args.next()) else {
        return Err("give the server's port and its Device instance".into());
    };
    let peer = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port.parse()?);
    let device = ObjectIdentifier::new(ObjectType::DEVICE, device.parse()?)?;
    greet(peer, device).await?;

    let mut failed = 0;
    for max_apdu in [480, 1476] {
        let client = BACnetClient::bip_builder()
            .interface(Ipv4Addr::LOCALHOST)
            .port(0)
            .broadcast_address(Ipv4Addr::LOCALHOST)
            .max_apdu_length(max_apdu)
            .build()
            .await?;
        failed += cases("client", max_apdu, &client, peer, device).await?;
        client.stop().await?;

        let identity = DeviceIdentity::new(4001, 0)?
            .with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)?
            .with_max_apdu(max_apdu)?;
        let points = PointList::new(DeviceInfo::new(4001).with_name("interop"), Vec::new());
        let mut node = Node::builder(BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST))
            .database(build_database(points, &identity)?)
            .device(identity)
            .server(read_only_server())
            .start()
            .await?;
        let client = node.client()?;
        failed += cases("node", max_apdu, &client, peer, device).await?;
        drop(client);
        node.stop().await?;
    }
    Ok(failed)
}

/// Wait until the server answers, and print what it says it is.
async fn greet(peer: SocketAddrV4, device: ObjectIdentifier) -> Result<(), Fault> {
    // It is just starting: ask twice a second, for ten seconds.
    let client = BACnetClient::bip_builder()
        .interface(Ipv4Addr::LOCALHOST)
        .port(0)
        .broadcast_address(Ipv4Addr::LOCALHOST)
        .apdu_timeout_ms(500)
        .apdu_retries(20)
        .build()
        .await?;
    let to = encode_bip_mac(peer.ip().octets(), peer.port());
    let mut said = Vec::new();
    for property in [
        PropertyIdentifier::VENDOR_NAME,
        PropertyIdentifier::MODEL_NAME,
        PropertyIdentifier::FIRMWARE_REVISION,
        PropertyIdentifier::PROTOCOL_REVISION,
    ] {
        let answer = client.read_property(&to, device, property, None).await?;
        said.push(match single(&answer.property_value)? {
            PropertyValue::CharacterString(text) => text,
            other => format!("{property} {other:?}"),
        });
    }
    println!("peer: {device}, {}", said.join(", "));
    client.stop().await?;
    Ok(())
}

/// Every case with one client, and how many failed.
async fn cases(
    who: &str,
    max_apdu: u16,
    client: &Client,
    peer: SocketAddrV4,
    device: ObjectIdentifier,
) -> Result<usize, Fault> {
    let mut relay = Relay::start(peer).await?;
    let mut failed = 0;
    let mut report = |case: String, seen: Result<String, String>| {
        let (mark, seen) = match seen {
            Ok(seen) => ("ok    ", seen),
            Err(wrong) => {
                failed += 1;
                ("FAILED", wrong)
            }
        };
        println!("{mark} {who:6} {max_apdu:4} octets, {case}: {seen}");
    };

    // Not one of the cases: the length to hold the list against.
    let length = client
        .read_property(&relay.mac, device, PropertyIdentifier::OBJECT_LIST, Some(0))
        .await?;
    let PropertyValue::Unsigned(length) = single(&length.property_value)? else {
        return Err("the object list's length is no Unsigned".into());
    };
    relay.skip();

    let started = Instant::now();
    let list = object_list(client, &relay.mac, device, length).await;
    let took = started.elapsed();
    let wire = relay
        .check(|noted| segmented_read(noted, ConfirmedServiceChoice::READ_PROPERTY, max_apdu))
        .await;
    let seen = list
        .as_ref()
        .map(|list| format!("{} of {length} objects", list.len()))
        .map_err(String::clone);
    report(
        "object list".into(),
        join(timely(seen, took), wire.map(described)),
    );

    // The server's own objects, or a guess that lets the other cases run.
    let inputs: Vec<ObjectIdentifier> = match &list {
        Ok(list) => list
            .iter()
            .filter(|object| object.object_type() == ObjectType::ANALOG_INPUT)
            .copied()
            .collect(),
        Err(_) => (1..=500)
            .map(|instance| ObjectIdentifier::new(ObjectType::ANALOG_INPUT, instance))
            .collect::<Result<_, _>>()?,
    };
    // The requests that don't fit one APDU of this size go in segments.
    for (objects, in_segments) in [(100, max_apdu == 480), (200, true), (500, true)] {
        // The one answer with more segments than the first and a window.
        let fills_a_window = objects == 500 && max_apdu == 480;
        let asked = inputs
            .get(..objects)
            .ok_or("the server has too few Analog Inputs")?;
        let started = Instant::now();
        let values = values_of(client, &relay.mac, asked).await;
        let took = started.elapsed();
        let wire = relay
            .check(|noted| {
                let service = ConfirmedServiceChoice::READ_PROPERTY_MULTIPLE;
                let read = segmented_read(noted, service, max_apdu)?;
                if in_segments == (read.request_segments < 2) {
                    return Err(format!("request in {} segments", read.request_segments));
                }
                if fills_a_window && read.acknowledged.len() < 3 {
                    return Err(format!("no window was filled: {}", described(read)));
                }
                Ok(read)
            })
            .await;
        let seen = match values {
            Ok(values) => same_alone(client, &relay.mac, asked, &values)
                .await
                .map(|()| format!("{0} of {0} values", objects * ASKED.len())),
            Err(wrong) => Err(wrong),
        };
        relay.skip();
        report(
            format!("ReadPropertyMultiple of {objects} objects"),
            join(timely(seen, took), wire.map(described)),
        );
    }

    let seen = notifications(client, &relay.mac, device).await;
    let wire = relay
        .check(|noted| {
            let requests = [
                ConfirmedServiceChoice::SUBSCRIBE_COV,
                ConfirmedServiceChoice::WRITE_PROPERTY,
            ];
            acknowledged_notifications(noted, 2, &requests)
        })
        .await;
    report(
        "confirmed COV".into(),
        join(
            seen.map_err(|error| error.to_string()),
            wire.map(|()| "each acknowledged once, before the next".into()),
        ),
    );
    Ok(failed)
}

/// What a read brought, with the time it took, which is wrong when it is long.
fn timely(seen: Result<String, String>, took: Duration) -> Result<String, String> {
    let (Ok(text) | Err(text)) = &seen;
    let text = format!("{text} in {took:.1?}");
    match seen {
        Ok(_) if took <= TIMELY => Ok(text),
        Ok(_) => Err(format!("{text}, more than {TIMELY:?}")),
        Err(_) => Err(text),
    }
}

/// What our end saw and what the wire showed; what is wrong with either.
fn join(seen: Result<String, String>, wire: Result<String, String>) -> Result<String, String> {
    match (seen, wire) {
        (Ok(seen), Ok(wire)) => Ok(format!("{seen}; {wire}")),
        (Ok(seen), Err(wire)) => Err(format!("{wire} ({seen})")),
        (Err(seen), Ok(wire)) => Err(format!("{seen} ({wire})")),
        (Err(seen), Err(wire)) => Err(format!("{seen}; {wire}")),
    }
}

fn described(read: SegmentedRead) -> String {
    let request = match read.request_segments {
        0 => "whole".into(),
        segments => format!("in {segments} segments"),
    };
    format!(
        "request {request}, answer in {} segments, window proposed {}, acknowledged {:?}",
        read.answer_segments, read.proposed_window, read.acknowledged
    )
}

/// The only application-tagged value in `octets`.
fn single(octets: &[u8]) -> Result<PropertyValue, String> {
    match decode_application_value(octets, 0) {
        Ok((value, end)) if end == octets.len() => Ok(value),
        Ok((value, _)) => Err(format!("more follows {value:?}")),
        Err(error) => Err(error.to_string()),
    }
}

/// Read the object list whole: `length` objects, each once, the Device too.
async fn object_list(
    client: &Client,
    to: &[u8; 6],
    device: ObjectIdentifier,
    length: u64,
) -> Result<Vec<ObjectIdentifier>, String> {
    let answer = client
        .read_property(to, device, PropertyIdentifier::OBJECT_LIST, None)
        .await
        .map_err(|error| error.to_string())?;
    let octets = &answer.property_value;
    let (mut list, mut at) = (Vec::new(), 0);
    while at < octets.len() {
        let (value, end) =
            decode_application_value(octets, at).map_err(|error| error.to_string())?;
        let PropertyValue::ObjectIdentifier(object) = value else {
            return Err(format!("{value:?} in the object list"));
        };
        list.push(object);
        at = end;
    }
    let different: HashSet<_> = list.iter().collect();
    if list.len() as u64 != length || different.len() != list.len() || !list.contains(&device) {
        return Err(format!(
            "{} objects, {} of them different, where the list has {length}",
            list.len(),
            different.len()
        ));
    }
    Ok(list)
}

/// Read two properties of each of `objects` with one ReadPropertyMultiple:
/// each value in the place it was asked for, a Real for the value and a name
/// no other object has.
async fn values_of(
    client: &Client,
    to: &[u8; 6],
    objects: &[ObjectIdentifier],
) -> Result<Vec<Vec<PropertyValue>>, String> {
    let request = objects
        .iter()
        .map(|&object_identifier| ReadAccessSpecification {
            object_identifier,
            list_of_property_references: ASKED
                .map(|property_identifier| PropertyReference {
                    property_identifier,
                    property_array_index: None,
                })
                .to_vec(),
        })
        .collect();
    let answer = client
        .read_property_multiple(to, request)
        .await
        .map_err(|error| error.to_string())?;
    let results = &answer.list_of_read_access_results;
    if results.len() != objects.len() {
        return Err(format!("results for {} objects", results.len()));
    }
    let (mut all, mut names) = (Vec::new(), HashSet::new());
    for (result, object) in results.iter().zip(objects) {
        let properties = result.list_of_results.iter();
        if result.object_identifier != *object
            || !properties.map(|value| value.property_identifier).eq(ASKED)
        {
            return Err(format!("not what was asked of {object}: {result:?}"));
        }
        let mut values = Vec::new();
        for value in &result.list_of_results {
            let octets = value.property_value.as_deref();
            values.push(single(
                octets.ok_or_else(|| format!("{object}: {value:?}"))?,
            )?);
        }
        match values.as_slice() {
            [PropertyValue::Real(_), PropertyValue::CharacterString(name)]
                if names.insert(name.clone()) =>
            {
                all.push(values);
            }
            _ => return Err(format!("{object} has {values:?}")),
        }
    }
    Ok(all)
}

/// Read the first, the middle and the last of `objects` again, each property
/// alone, and compare.
async fn same_alone(
    client: &Client,
    to: &[u8; 6],
    objects: &[ObjectIdentifier],
    values: &[Vec<PropertyValue>],
) -> Result<(), String> {
    for at in [0, objects.len() / 2, objects.len() - 1] {
        for (property, together) in ASKED.into_iter().zip(&values[at]) {
            let answer = client
                .read_property(to, objects[at], property, None)
                .await
                .map_err(|error| error.to_string())?;
            let alone = single(&answer.property_value)?;
            if alone != *together {
                return Err(format!(
                    "{property} of {} is {together:?} among others and {alone:?} alone",
                    objects[at]
                ));
            }
        }
    }
    Ok(())
}

/// Subscribe to an Analog Value with confirmed notifications, take the one
/// that every subscription starts with, write a new value, take the
/// notification of that, and cancel the subscription.
async fn notifications(
    client: &Client,
    to: &[u8; 6],
    device: ObjectIdentifier,
) -> Result<String, Fault> {
    let point = ObjectIdentifier::new(ObjectType::ANALOG_VALUE, 1)?;
    let mut events = client.cov_notifications();
    client
        .subscribe_cov(to, PROCESS, point, true, Some(60))
        .await?;
    let first = notified(&mut events, device, point).await?;
    let mut value = BytesMut::new();
    encode_app_real(&mut value, first + 10.0);
    client
        .write_property(
            to,
            point,
            PropertyIdentifier::PRESENT_VALUE,
            None,
            value.to_vec(),
            None,
        )
        .await?;
    let second = notified(&mut events, device, point).await?;
    client.unsubscribe_cov(to, PROCESS, point).await?;
    if second != first + 10.0 {
        return Err(format!("{second} came after {first}, written was {}", first + 10.0).into());
    }
    Ok(format!("notified of {first} and, once written, {second}"))
}

/// The present value in the next notification, which must be the confirmed
/// one we asked for.
async fn notified(
    events: &mut broadcast::Receiver<CovEvent>,
    device: ObjectIdentifier,
    point: ObjectIdentifier,
) -> Result<f32, Fault> {
    let event = tokio::time::timeout(NOTIFIED, events.recv())
        .await
        .map_err(|_| format!("no notification in {NOTIFIED:?}"))??;
    let received = event.object().ok_or("a notification of several objects")?;
    let notification = &received.notification;
    let value = notification
        .list_of_values
        .iter()
        .find(|value| value.property_identifier == PropertyIdentifier::PRESENT_VALUE)
        .ok_or("a notification without a present value")?;
    match single(&value.value)? {
        PropertyValue::Real(value)
            if received.delivery == CovNotificationDelivery::Confirmed
                && notification.subscriber_process_identifier == PROCESS
                && notification.initiating_device_identifier == device
                && notification.monitored_object_identifier == point =>
        {
            Ok(value)
        }
        _ => Err(format!("not the notification we asked for: {received:?}").into()),
    }
}
