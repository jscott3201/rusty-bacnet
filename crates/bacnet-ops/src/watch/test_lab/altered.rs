//! The lab device's answers to ReadPropertyMultiple, changed on their way
//! to the client (#3158): a device that leaves results or elements out, or
//! sends them in another order than asked.

use bacnet_encoding::npdu::{decode_npdu, encode_npdu};
use bacnet_encoding::primitives::encode_app_object_id;
use bacnet_services::rpm::{ReadAccessResult, ReadPropertyMultipleACK};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bytes::BytesMut;

use super::link::is_ack_of;
use super::{Quirks, RPM, oid};

/// What is done to an answer's results.
pub(in crate::watch) type Alter = fn(&mut Vec<ReadAccessResult>);

/// `npdu` as [`Quirks::alter_rpm`], [`Quirks::unnamed`] and
/// [`Quirks::named`] have it: changed when it is an answer to an RPM, else as
/// it came.
pub(super) fn rpm(quirks: &Quirks, mut npdu: ReceivedNpdu) -> ReceivedNpdu {
    let alter = *quirks.alter_rpm.lock().unwrap();
    let unnamed = quirks.unnamed.lock().unwrap();
    let named = *quirks.named.lock().unwrap();
    if alter.is_none() && unnamed.row.is_none() && named.is_none() {
        return npdu;
    }
    if !is_ack_of(&npdu, 3, RPM) {
        return npdu;
    }
    let mut answer = decode_npdu(npdu.npdu.clone()).unwrap();
    let apdu = std::mem::take(&mut answer.payload);
    assert_eq!(apdu[0], 0x30, "the lab's answers fit one APDU");
    let mut ack = ReadPropertyMultipleACK::decode(&apdu.slice(3..)).unwrap();
    if let Some(alter) = alter {
        alter(&mut ack.list_of_read_access_results);
    }
    if let Some(named) = named {
        name(&mut ack.list_of_read_access_results, named);
    }
    unnamed.fail_row(&mut ack.list_of_read_access_results);
    let mut altered = BytesMut::from(&apdu[..3]);
    ack.encode(&mut altered).unwrap();
    answer.payload = altered.freeze();
    let mut frame = BytesMut::new();
    encode_npdu(&mut frame, &answer).unwrap();
    npdu.npdu = frame.freeze();
    npdu
}

/// The rows of an answer that asked the device for itself by the wildcard
/// instance: the question which it is, and before that its time of restart,
/// if a poll had it (#3233).
pub(super) fn own(results: &mut [ReadAccessResult]) -> &mut [ReadAccessResult] {
    let question = |result: &ReadAccessResult| {
        let of_device = result.object_identifier.object_type() == ObjectType::DEVICE;
        let mut asked = result.list_of_results.iter();
        of_device && asked.any(|of| of.property_identifier == PropertyIdentifier::OBJECT_IDENTIFIER)
    };
    let end = results.iter().take(2).position(question);
    &mut results[..end.map_or(0, |at| at + 1)]
}

/// The device's [`own`] rows of `results` name it `instance`.
fn name(results: &mut [ReadAccessResult], instance: u32) {
    for row in own(results) {
        row.object_identifier = oid(ObjectType::DEVICE, instance);
        let mut value = BytesMut::new();
        encode_app_object_id(&mut value, &row.object_identifier);
        let named = row.list_of_results.iter_mut().filter(|of| {
            of.property_identifier == PropertyIdentifier::OBJECT_IDENTIFIER
                && of.property_value.is_some()
        });
        for element in named {
            element.property_value = Some(value.clone().freeze());
        }
    }
}
