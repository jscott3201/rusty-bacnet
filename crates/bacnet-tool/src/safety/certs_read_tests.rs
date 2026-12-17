//! [`read`] against a scripted device on the shared test transport
//! (#3117): the Files its BACnet/SC port names; none for a device with no
//! Network Port or with one of another standard network type; and, when
//! the Files can't be learned, each reason in its own text: silence, an
//! Abort (one for a read too long apart), also one that ends the port's
//! read alone or one row of it, the device's Error or Reject, an
//! Object_List read only in part, an answer that doesn't decode, a port of
//! a vendor's network type or one whose type doesn't decode, and a
//! BACnet/SC port that names no File, as a device before revision 24
//! answers. On paused time.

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
/// the Device, Files 5 to 8 and, with a `port`, Network Port 2.
fn object_list(
    read: &ReadPropertyRequest,
    port: bool,
    device: Device,
) -> Result<Vec<u8>, (ErrorClass, ErrorCode)> {
    let mut objects = vec![object(ObjectType::DEVICE, DEVICE)];
    objects.extend((5..=8).map(|instance| object(ObjectType::FILE, instance)));
    if port {
        objects.push(object(ObjectType::NETWORK_PORT, 2));
    }
    let list: Vec<PropertyValue> = objects
        .into_iter()
        .map(PropertyValue::ObjectIdentifier)
        .collect();
    let refused = (ErrorClass::DEVICE, ErrorCode::OTHER);
    match (device, read.property_array_index) {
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
        let (kind, named) = port?;
        let results = (read.list_of_read_access_specs.iter())
            .map(|spec| ReadAccessResult {
                object_identifier: spec.object_identifier,
                list_of_results: (spec.list_of_property_references.iter())
                    .map(|row| port_row(row.property_identifier, kind, named))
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
async fn read_of(device: Device) -> Result<Vec<ObjectIdentifier>, &'static str> {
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
        assert_eq!(read_of(device).await, Err(why), "{device:?}");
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
        let read = read_of(Device::PortAborts { aborted, named }).await;
        assert_eq!(read, Err(ABORTED), "{aborted:?}");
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
    let mixed = read_of(Device::PortAborts {
        aborted,
        named: false,
    })
    .await;
    assert_eq!(mixed, Err(ABORTED));
}
