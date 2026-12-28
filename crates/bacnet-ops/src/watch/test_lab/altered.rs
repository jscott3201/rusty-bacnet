//! The lab device's answers to ReadPropertyMultiple, changed on their way
//! to the client (#3158): a device that leaves results or elements out, or
//! sends them in another order than asked.

use bacnet_encoding::npdu::decode_npdu;
use bacnet_services::rpm::{ReadAccessResult, ReadPropertyMultipleACK};
use bacnet_transport::port::ReceivedNpdu;
use bytes::BytesMut;

use super::link::is_ack_of;
use super::{Quirks, RPM};

/// What is done to an answer's results.
pub(in crate::watch) type Alter = fn(&mut Vec<ReadAccessResult>);

/// `npdu` as [`Quirks::alter_rpm`] and [`Quirks::unnamed`] have it: changed
/// when it is an answer to an RPM, else as it came.
pub(super) fn rpm(quirks: &Quirks, mut npdu: ReceivedNpdu) -> ReceivedNpdu {
    let alter = *quirks.alter_rpm.lock().unwrap();
    let unnamed = quirks.unnamed.lock().unwrap();
    if alter.is_none() && unnamed.row.is_none() {
        return npdu;
    }
    if !is_ack_of(&npdu, 3, RPM) {
        return npdu;
    }
    let apdu = decode_npdu(npdu.npdu.clone()).unwrap().payload;
    assert_eq!(apdu[0], 0x30, "the lab's answers fit one APDU");
    let mut ack = ReadPropertyMultipleACK::decode(&apdu.slice(3..)).unwrap();
    if let Some(alter) = alter {
        alter(&mut ack.list_of_read_access_results);
    }
    unnamed.fail_row(&mut ack.list_of_read_access_results);
    let mut frame = BytesMut::from(&[1, 0][..]);
    frame.extend_from_slice(&apdu[..3]);
    ack.encode(&mut frame).unwrap();
    npdu.npdu = frame.freeze();
    npdu
}
