//! [`read`] against a scripted device on the shared test transport
//! (#3117): the Files its BACnet/SC port names; none for a device with no
//! Network Port or with one of another standard network type; and, when
//! the Files can't be learned, each reason in its own text: silence, an
//! Abort (one for a read too long apart), also one that ends the port's
//! read alone or one row of it, the device's Error or Reject, an
//! Object_List read only in part, an answer that doesn't decode, a port of
//! a vendor's network type or one whose type doesn't decode, and a
//! BACnet/SC port that names no File, as a device before revision 24
//! answers. An Object_List or a signing request's reference that says less
//! than it was asked is such a failure too, and a File one port names is
//! known whatever became of another's read (#3130). On paused time.

use std::time::Duration;

use bacnet_client::client::ClientConfig;
use bacnet_encoding::apdu::{
    AbortPdu, Apdu, ComplexAck, ErrorPdu, RejectPdu, decode_apdu, encode_apdu,
};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_encoding::primitives::encode_property_value;
use bacnet_services::read_property::{ReadPropertyACK, ReadPropertyRequest};
use bacnet_services::rpm::{
    ReadAccessResult, ReadPropertyMultipleACK, ReadPropertyMultipleRequest, ReadResultElement,
};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{SentFrame, TestTransport};
use bacnet_types::enums::{
    ConfirmedServiceChoice, ErrorClass, ErrorCode, NetworkType, RejectReason,
};
use bacnet_types::primitives::PropertyValue;
use bytes::BytesMut;
use tokio::sync::mpsc;

use super::*;

const CLIENT: [u8; 6] = [10, 0, 0, 1, 0xBA, 0xC0];
const AT: [u8; 6] = [10, 0, 0, 2, 0xBA, 0xC0];
const DEVICE: u32 = 7;

/// How the scripted device answers every confirmed request.
#[derive(Debug, Clone, Copy)]
enum Device {
    /// Its Object_List holds Files 5 to 8 and Network Port 2, of network
    /// type `kind`, which names Files 5 to 7 for its certificates when
    /// `named`, and otherwise doesn't know those properties.
    Port { kind: u32, named: bool },
    /// As `Port` of BACnet/SC, naming Files 5 to 7 when `named`, but it
    /// aborts every ReadPropertyMultiple, and each ReadProperty of the
    /// port's properties in `aborted`.
    PortAborts {
        aborted: &'static [PropertyIdentifier],
        named: bool,
    },
    /// As `Port` of BACnet/SC naming its Files, with a Network_Type that is
    /// a Boolean.
    OddType,
    /// Its Object_List can't be read whole: element 0 says six objects,
    /// elements 1 and 2 answer, and element 3 is the device's Error.
    PartList,
    /// Every answer is an ack whose contents don't decode.
    Garbled,
    /// As `Port` of BACnet/SC naming its Files, its Object_List this.
    Lists(List),
    /// As `Port` of BACnet/SC naming its Files, its signing request's
    /// reference this.
    Request(Request),
    /// As `Port` of BACnet/SC, naming File 5 for its operational
    /// certificate, but its issuers' reference doesn't decode.
    OddIssuers,
    /// Network Ports 1 to 3: `sc` is a BACnet/SC port naming its Files and
    /// each other one is this.
    Ports { sc: u32, others: Other },
    /// Its Object_List holds Files 5 to 8 and no Network Port.
    NoPort,
    /// No answer.
    Silent,
    /// An Abort for this reason.
    Aborts(AbortReason),
    /// A Reject.
    Rejects,
    /// An Error.
    Errs,
}

/// An Object_List that says less than it was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    /// Every object, then an element that doesn't decode.
    MalformedEnd,
    /// Nothing.
    Empty,
    /// A context-tagged value.
    ContextTag,
    /// A Null where the Network Port was.
    OddValue,
    /// Every object but the Device.
    NoDevice,
    /// Refused whole; read an element at a time, the Network Port's
    /// doesn't decode.
    MalformedElement,
    /// The same, that element holding nothing.
    EmptyElement,
    /// The same, that element the Device again.
    SameElement,
}

/// What a port answers for its signing request's reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Request {
    /// File 8.
    Named,
    /// This Error.
    Error(ErrorClass, ErrorCode),
    /// A value that doesn't decode.
    Malformed,
    /// A Null.
    Odd,
    /// An Analog Value.
    OtherType,
    /// Nothing: the answer has no row for it.
    Missing,
}

/// What stands beside a BACnet/SC port that names its Files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Other {
    /// A port of a vendor's network type.
    Vendor,
    /// One that doesn't answer.
    Silent,
}

/// A Real three octets long: well framed, but no value.
const MALFORMED: [u8; 4] = [0x43, 0, 0, 0];

fn object(object_type: ObjectType, instance: u32) -> ObjectIdentifier {
    ObjectIdentifier::new(object_type, instance).unwrap()
}

fn encoded(values: &[PropertyValue]) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for value in values {
        encode_property_value(&mut buf, value).unwrap();
    }
    buf.to_vec()
}

/// Network Port 2's `property`, of network type `kind` (a Boolean when
/// `None`), naming its Files when `named`; an unknown property's error
/// otherwise.
fn port_row(property: PropertyIdentifier, kind: Option<u32>, named: bool) -> ReadResultElement {
    use PropertyIdentifier as P;
    let file = |instance| PropertyValue::ObjectIdentifier(object(ObjectType::FILE, instance));
    let value = match property {
        P::NETWORK_TYPE => {
            Some(vec![kind.map_or(
                PropertyValue::Boolean(true),
                PropertyValue::Enumerated,
            )])
        }
        P::OPERATIONAL_CERTIFICATE_FILE if named => Some(vec![file(5)]),
        P::ISSUER_CERTIFICATE_FILES if named => Some(vec![file(6), file(7)]),
        P::CHANGES_PENDING => Some(vec![PropertyValue::Boolean(false)]),
        _ => None,
    };
    let unknown = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
    ReadResultElement {
        property_identifier: property,
        property_array_index: None,
        error: value.is_none().then_some(unknown),
        property_value: value.map(|value| encoded(&value).into()),
    }
}

/// What Network Port `port` of `device` answers for `property`, by the
/// `kind` and `named` of the ports: `None` when its row is missing.
fn port_answer(
    device: Device,
    port: u32,
    property: PropertyIdentifier,
    (kind, named): (Option<u32>, bool),
) -> Option<ReadResultElement> {
    use PropertyIdentifier as P;
    let row = port_row(property, kind, named);
    let holds = |octets: Vec<u8>| ReadResultElement {
        property_identifier: property,
        property_array_index: None,
        error: None,
        property_value: Some(octets.into()),
    };
    match (device, property) {
        (Device::Ports { sc, .. }, _) if port != sc => Some(port_row(property, Some(64), false)),
        (Device::OddIssuers, P::ISSUER_CERTIFICATE_FILES) => Some(holds(MALFORMED.to_vec())),
        (Device::Request(request), P::CERTIFICATE_SIGNING_REQUEST_FILE) => match request {
            Request::Named => Some(holds(encoded(&[PropertyValue::ObjectIdentifier(object(
                ObjectType::FILE,
                8,
            ))]))),
            Request::Error(class, code) => Some(ReadResultElement {
                error: Some((class, code)),
                ..row
            }),
            Request::Malformed => Some(holds(MALFORMED.to_vec())),
            Request::Odd => Some(holds(encoded(&[PropertyValue::Null]))),
            Request::OtherType => Some(holds(encoded(&[PropertyValue::ObjectIdentifier(object(
                ObjectType::ANALOG_VALUE,
                8,
            ))]))),
            Request::Missing => None,
        },
        _ => Some(row),
    }
}

/// An Abort of `invoke_id` for `abort_reason`.
fn abort(invoke_id: u8, abort_reason: AbortReason) -> Apdu {
    Apdu::Abort(AbortPdu {
        sent_by_server: true,
        invoke_id,
        abort_reason,
    })
}

/// The device's Error to `invoke_id`, a request for `service_choice`.
fn error(
    invoke_id: u8,
    service_choice: ConfirmedServiceChoice,
    code: (ErrorClass, ErrorCode),
) -> Apdu {
    Apdu::Error(ErrorPdu {
        invoke_id,
        service_choice,
        error_class: code.0,
        error_code: code.1,
        error_data: Default::default(),
    })
}

/// The device's Object_List as `read`, element `index` of it, asks for:
/// the Device, Files 5 to 8 and, with a `port`, Network Port 2, or the
/// three of [`Device::Ports`].
fn object_list(
    read: &ReadPropertyRequest,
    port: bool,
    device: Device,
) -> Result<Vec<u8>, (ErrorClass, ErrorCode)> {
    let mut objects = vec![object(ObjectType::DEVICE, DEVICE)];
    objects.extend((5..=8).map(|instance| object(ObjectType::FILE, instance)));
    match device {
        Device::Ports { .. } => {
            objects.extend((1..=3).map(|port| object(ObjectType::NETWORK_PORT, port)));
        }
        _ if port => objects.push(object(ObjectType::NETWORK_PORT, 2)),
        _ => {}
    }
    if let Device::Lists(List::NoDevice) = device {
        objects.remove(0);
    }
    let list: Vec<PropertyValue> = objects
        .into_iter()
        .map(PropertyValue::ObjectIdentifier)
        .collect();
    let refused = (ErrorClass::DEVICE, ErrorCode::OTHER);
    match (device, read.property_array_index) {
        (Device::Lists(list_is), None) => match list_is {
            List::MalformedEnd => Ok([encoded(&list), MALFORMED.to_vec()].concat()),
            List::Empty => Ok(Vec::new()),
            List::ContextTag => Ok(vec![0x09, 0x05]),
            List::OddValue => {
                let but_port = &list[..list.len() - 1];
                Ok([encoded(but_port), encoded(&[PropertyValue::Null])].concat())
            }
            List::NoDevice => Ok(encoded(&list)),
            List::MalformedElement | List::EmptyElement | List::SameElement => Err(refused),
        },
        (Device::Lists(List::MalformedElement), Some(6)) => Ok(MALFORMED.to_vec()),
        (Device::Lists(List::EmptyElement), Some(6)) => Ok(Vec::new()),
        (Device::Lists(List::SameElement), Some(6)) => Ok(encoded(&list[..1])),
        (Device::PartList, None | Some(3..)) => Err(refused),
        (Device::PartList, Some(0)) => Ok(encoded(&[PropertyValue::Unsigned(6)])),
        (_, Some(0)) => Ok(encoded(&[PropertyValue::Unsigned(list.len() as u64)])),
        (_, Some(index)) => Ok(encoded(&list[index as usize - 1..][..1])),
        (_, None) => Ok(encoded(&list)),
    }
}

/// The scripted device's answer to `frame`, as `device` says: its
/// Object_List or its port's property for a ReadProperty, its port's rows
/// for a ReadPropertyMultiple.
fn answer(frame: &SentFrame, device: Device) -> Option<Apdu> {
    let Ok(Apdu::ConfirmedRequest(request)) = decode_apdu(frame.decode_npdu().payload) else {
        return None;
    };
    let (invoke_id, service_choice) = (request.invoke_id, request.service_choice);
    let sc = NetworkType::SECURE_CONNECT.to_raw();
    let rp = service_choice == ConfirmedServiceChoice::READ_PROPERTY;
    let port = match device {
        Device::Silent => return None,
        Device::Aborts(abort_reason) => return Some(abort(invoke_id, abort_reason)),
        Device::Rejects => {
            return Some(Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason: RejectReason::UNRECOGNIZED_SERVICE,
            }));
        }
        Device::Errs => {
            let code = (ErrorClass::DEVICE, ErrorCode::OTHER);
            return Some(error(invoke_id, service_choice, code));
        }
        Device::PortAborts { .. } if !rp => return Some(abort(invoke_id, AbortReason::OTHER)),
        Device::Garbled => None,
        Device::NoPort | Device::PartList => None,
        Device::OddType => Some((None, true)),
        Device::Lists(_) | Device::Request(_) | Device::OddIssuers | Device::Ports { .. } => {
            Some((Some(sc), true))
        }
        Device::PortAborts { named, .. } => Some((Some(sc), named)),
        Device::Port { kind, named } => Some((Some(kind), named)),
    };
    let mut ack = BytesMut::new();
    if matches!(device, Device::Garbled) {
        ack.extend_from_slice(&[0xFF, 0xFF]);
    } else if rp {
        let read = ReadPropertyRequest::decode(&request.service_request).ok()?;
        let value = if read.object_identifier.object_type() == ObjectType::NETWORK_PORT {
            let property = read.property_identifier;
            if let Device::PortAborts { aborted, .. } = device
                && aborted.contains(&property)
            {
                return Some(abort(invoke_id, AbortReason::OTHER));
            }
            let (kind, named) = port?;
            let row = port_row(property, kind, named);
            match (row.property_value, row.error) {
                (Some(value), _) => value.to_vec(),
                (None, code) => return Some(error(invoke_id, service_choice, code?)),
            }
        } else {
            match object_list(&read, port.is_some(), device) {
                Ok(value) => value,
                Err(code) => return Some(error(invoke_id, service_choice, code)),
            }
        };
        ReadPropertyACK {
            object_identifier: read.object_identifier,
            property_identifier: read.property_identifier,
            property_array_index: read.property_array_index,
            property_value: value,
        }
        .encode(&mut ack)
        .unwrap();
    } else {
        let read = ReadPropertyMultipleRequest::decode(&request.service_request).ok()?;
        let answers = port?;
        let asked = read.list_of_read_access_specs[0].object_identifier;
        if let Device::Ports { sc, others } = device
            && others == Other::Silent
            && asked.instance_number() != sc
        {
            return None;
        }
        let results = (read.list_of_read_access_specs.iter())
            .map(|spec| ReadAccessResult {
                object_identifier: spec.object_identifier,
                list_of_results: (spec.list_of_property_references.iter())
                    .filter_map(|row| {
                        let port = spec.object_identifier.instance_number();
                        port_answer(device, port, row.property_identifier, answers)
                    })
                    .collect(),
            })
            .collect();
        ReadPropertyMultipleACK {
            list_of_read_access_results: results,
        }
        .encode(&mut ack)
        .unwrap();
    }
    Some(Apdu::ComplexAck(ComplexAck {
        segmented: false,
        more_follows: false,
        invoke_id,
        sequence_number: None,
        proposed_window_size: None,
        service_choice,
        service_ack: ack.freeze(),
    }))
}

/// What [`read`] learns of the scripted `device`.
async fn read_of(device: Device) -> Result<Vec<ObjectIdentifier>, Unlearned> {
    let (inbox, inbound) = mpsc::channel(32);
    let transport = TestTransport::builder()
        .local_mac(&CLIENT)
        .inbound(inbound)
        .on_send(move |frame| {
            let inbox = inbox.clone();
            async move {
                if let Some(reply) = answer(&frame, device) {
                    let mut payload = BytesMut::new();
                    encode_apdu(&mut payload, &reply).unwrap();
                    let mut npdu = BytesMut::new();
                    let back = Npdu {
                        payload: payload.freeze(),
                        ..Npdu::default()
                    };
                    encode_npdu(&mut npdu, &back).unwrap();
                    let from = ReceivedNpdu::unverified(
                        npdu.freeze(),
                        frame.mac.clone(),
                        false,
                        Vec::new(),
                        None,
                    );
                    let _ = inbox.send(from).await;
                }
                Ok(())
            }
        })
        .build();
    let config = ClientConfig {
        requests: bacnet_types::request_settings::RequestSettings::new()
            .with_apdu_timeout(Duration::from_millis(500))
            .with_apdu_retries(0),
        ..ClientConfig::default()
    };
    let client = BACnetClient::start(config, transport).await.unwrap();
    client.add_device(DEVICE, &AT).await.unwrap();
    let address = DeviceAddress::local(&AT).unwrap();
    read(&client, &RequestLimits::new(0), &address, Some(DEVICE)).await
}

/// Why [`read`] can't learn all the Files of the scripted `device`.
async fn why_of(device: Device) -> &'static str {
    read_of(device).await.unwrap_err().why
}

/// A BACnet/SC port names its operational certificate's File and its
/// issuers'; a device with no Network Port, or with one of another
/// standard network type, names none.
#[tokio::test(start_paused = true)]
async fn the_files_a_bacnet_sc_port_names_and_none_without_one() {
    let sc = NetworkType::SECURE_CONNECT.to_raw();
    let named = read_of(Device::Port {
        kind: sc,
        named: true,
    })
    .await;
    let files = [5, 6, 7].map(|instance| object(ObjectType::FILE, instance));
    assert_eq!(named.unwrap(), files);
    assert_eq!(read_of(Device::NoPort).await.unwrap(), []);
    let ipv4 = NetworkType::IPV4.to_raw();
    let other = read_of(Device::Port {
        kind: ipv4,
        named: false,
    })
    .await;
    assert_eq!(other.unwrap(), []);
}

/// Each way the Files can't be learned has its own reason: the device
/// silent, an Abort, an Abort for a read too long, an Error or Reject, a
/// port of a vendor's network type, and a BACnet/SC port that doesn't
/// know the File properties, as one before revision 24.
#[tokio::test(start_paused = true)]
async fn each_way_the_files_are_unknown_says_why() {
    let sc = NetworkType::SECURE_CONNECT.to_raw();
    let cases = [
        (Device::Silent, SILENT),
        (Device::Aborts(AbortReason::OTHER), ABORTED),
        (
            Device::Aborts(AbortReason::SEGMENTATION_NOT_SUPPORTED),
            TOO_LONG,
        ),
        (Device::Rejects, REFUSED),
        (Device::Errs, REFUSED),
        (
            Device::Port {
                kind: 64,
                named: false,
            },
            VENDOR_TYPE,
        ),
        (
            Device::Port {
                kind: sc,
                named: false,
            },
            UNNAMED,
        ),
        (Device::OddType, UNDECODED),
        (Device::PartList, PARTIAL_LIST),
        (Device::Garbled, FAILED),
    ];
    for (device, why) in cases {
        assert_eq!(why_of(device).await, why, "{device:?}");
    }
}

/// An Abort that ends the port's read, once its Object_List has answered,
/// is never the device's answer: not its refusal, nor a port that names no
/// File. The ReadPropertyMultiple aborts, and then each ReadProperty: of
/// every property, of the operational certificate's File alone, or of the
/// signing request's File alone. One of Changes_Pending alone leaves the
/// Files known. Beside the device's Error for the certificate Files, an
/// Abort of the signing request's File still wins.
#[tokio::test(start_paused = true)]
async fn an_abort_of_the_port_s_read_is_no_answer() {
    use PropertyIdentifier as P;
    let cases: [&'static [P]; 3] = [
        &ScPortFiles::PROPERTIES,
        &[P::OPERATIONAL_CERTIFICATE_FILE],
        &[P::CERTIFICATE_SIGNING_REQUEST_FILE],
    ];
    for aborted in cases {
        let named = true;
        let read = why_of(Device::PortAborts { aborted, named }).await;
        assert_eq!(read, ABORTED, "{aborted:?}");
    }
    let files = [5, 6, 7].map(|instance| object(ObjectType::FILE, instance));
    let aborted = &[P::CHANGES_PENDING];
    let pending = read_of(Device::PortAborts {
        aborted,
        named: true,
    })
    .await;
    assert_eq!(pending.unwrap(), files);
    // The device's Error for each certificate File beside an Abort of the
    // signing request's: the Abort wins, as the read isn't finished.
    let aborted = &[P::CERTIFICATE_SIGNING_REQUEST_FILE];
    let mixed = why_of(Device::PortAborts {
        aborted,
        named: false,
    })
    .await;
    assert_eq!(mixed, ABORTED);
}

/// What the desk and the CLI make of File `instance`, once `read` says
/// this.
fn judge(read: &Result<Vec<ObjectIdentifier>, Unlearned>, instance: u32) -> Option<&'static str> {
    judged(object(ObjectType::FILE, instance), read.as_deref())
}

/// An Object_List that doesn't decode whole, holds something other than
/// an object identifier, or leaves out the Device object every device has,
/// says nothing of the ports it leaves out: every File is for a person,
/// never one no port names. So is one an element of which doesn't decode
/// or repeats another.
/// The Files a port it does hold names are known all the same.
#[tokio::test(start_paused = true)]
async fn an_object_list_that_says_less_is_no_answer() {
    let cases = [
        (List::MalformedEnd, false),
        (List::Empty, false),
        (List::ContextTag, false),
        (List::OddValue, false),
        (List::NoDevice, true),
        (List::MalformedElement, false),
        (List::EmptyElement, false),
        (List::SameElement, false),
    ];
    for (list, holds_port) in cases {
        let read = read_of(Device::Lists(list)).await;
        let named = if holds_port {
            CERTIFICATE_FILE
        } else {
            ODD_LIST
        };
        assert_eq!(judge(&read, 5), Some(named), "{list:?}");
        assert_eq!(judge(&read, 8), Some(ODD_LIST), "{list:?}");
    }
}

/// Only a File's identifier says which one holds the signing request, and
/// only UNKNOWN_PROPERTY that there is none: any other answer leaves
/// it unknown, so that a File no reference names may be it. The
/// certificates' Files are known all the same.
#[tokio::test(start_paused = true)]
async fn a_signing_request_s_reference_that_can_t_be_read_is_no_answer() {
    let (property, unknown) = (ErrorClass::PROPERTY, ErrorCode::UNKNOWN_PROPERTY);
    let cases = [
        (Request::Named, Some(CERTIFICATE_FILE)),
        (Request::Error(property, unknown), None),
        (
            Request::Error(property, ErrorCode::READ_ACCESS_DENIED),
            Some(REFUSED),
        ),
        (
            Request::Error(ErrorClass::DEVICE, ErrorCode::OPERATIONAL_PROBLEM),
            Some(REFUSED),
        ),
        (Request::Malformed, Some(ODD_REQUEST)),
        (Request::Odd, Some(ODD_REQUEST)),
        (Request::OtherType, Some(ODD_REQUEST)),
        (Request::Missing, Some(ODD_REQUEST)),
    ];
    for (request, why) in cases {
        let read = read_of(Device::Request(request)).await;
        assert_eq!(judge(&read, 8), why, "{request:?}");
        assert_eq!(judge(&read, 5), Some(CERTIFICATE_FILE), "{request:?}");
    }
}

/// A File a port names is known to be, whatever became of another port's
/// read, before it or after, or of another reference of its own; a File no
/// readable one names may be one the others do. A second port that doesn't
/// answer ends the read: the port after it isn't asked.
#[tokio::test(start_paused = true)]
async fn a_file_a_port_names_is_known_whatever_else_failed() {
    let ports = |sc, others| Device::Ports { sc, others };
    let cases = [
        (ports(1, Other::Vendor), VENDOR_TYPE),
        (ports(2, Other::Vendor), VENDOR_TYPE),
        (ports(3, Other::Vendor), VENDOR_TYPE),
        (ports(1, Other::Silent), SILENT),
        (ports(2, Other::Silent), SILENT),
        (Device::OddIssuers, UNNAMED),
    ];
    for (device, why) in cases {
        let read = read_of(device).await;
        assert_eq!(judge(&read, 5), Some(CERTIFICATE_FILE), "{device:?}");
        assert_eq!(judge(&read, 8), Some(why), "{device:?}");
    }
    let gone = read_of(ports(3, Other::Silent)).await;
    assert_eq!(gone, Err(SILENT.into()), "two silent ports, then no more");
}
