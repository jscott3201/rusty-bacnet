//! [`read`] against a scripted device on the shared test transport
//! (#3117): the Files its BACnet/SC port names; none for a device with no
//! Network Port or with one of another standard network type; and, when
//! the Files can't be learned, each reason in its own text: silence, an
//! Abort (one for a read too long apart), the device's Error or Reject, a
//! port of a vendor's network type, and a BACnet/SC port that names no
//! File, as a device before revision 24 answers. On paused time.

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

/// Network Port 2's `property`, of network type `kind`, naming its Files
/// when `named`; an unknown property's error otherwise.
fn port_row(property: PropertyIdentifier, kind: u32, named: bool) -> ReadResultElement {
    use PropertyIdentifier as P;
    let file = |instance| PropertyValue::ObjectIdentifier(object(ObjectType::FILE, instance));
    let value = match property {
        P::NETWORK_TYPE => Some(vec![PropertyValue::Enumerated(kind)]),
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

/// The scripted device's answer to `frame`, as `device` says: its
/// Object_List for a ReadProperty, its port's rows for a
/// ReadPropertyMultiple.
fn answer(frame: &SentFrame, device: Device) -> Option<Apdu> {
    let Ok(Apdu::ConfirmedRequest(request)) = decode_apdu(frame.decode_npdu().payload) else {
        return None;
    };
    let (invoke_id, service_choice) = (request.invoke_id, request.service_choice);
    let port = match device {
        Device::Silent => return None,
        Device::Aborts(abort_reason) => {
            return Some(Apdu::Abort(AbortPdu {
                sent_by_server: true,
                invoke_id,
                abort_reason,
            }));
        }
        Device::Rejects => {
            return Some(Apdu::Reject(RejectPdu {
                invoke_id,
                reject_reason: RejectReason::UNRECOGNIZED_SERVICE,
            }));
        }
        Device::Errs => {
            return Some(Apdu::Error(ErrorPdu {
                invoke_id,
                service_choice,
                error_class: ErrorClass::DEVICE,
                error_code: ErrorCode::OTHER,
                error_data: Default::default(),
            }));
        }
        Device::NoPort => None,
        Device::Port { kind, named } => Some((kind, named)),
    };
    let mut ack = BytesMut::new();
    if service_choice == ConfirmedServiceChoice::READ_PROPERTY {
        let read = ReadPropertyRequest::decode(&request.service_request).ok()?;
        let mut objects = vec![object(ObjectType::DEVICE, DEVICE)];
        objects.extend((5..=8).map(|instance| object(ObjectType::FILE, instance)));
        if port.is_some() {
            objects.push(object(ObjectType::NETWORK_PORT, 2));
        }
        let list: Vec<PropertyValue> = objects
            .into_iter()
            .map(PropertyValue::ObjectIdentifier)
            .collect();
        ReadPropertyACK {
            object_identifier: read.object_identifier,
            property_identifier: read.property_identifier,
            property_array_index: None,
            property_value: encoded(&list),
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
    ];
    for (device, why) in cases {
        assert_eq!(read_of(device).await, Err(why), "{device:?}");
    }
}
