//! What the `npdu_decode` target checks, for any octets:
//!
//! - [`Npdu::decode`] and [`Npdu::decode_inline`] give the same result, and
//!   that result is the one [`reference`] reads from the input with its own
//!   walk over the NPCI's layout (Clause 6.2): every field of an accepted
//!   NPDU and where its payload starts, or the first fault in field order,
//!   an over-long DLEN or SLEN with the DNET and the SNET and SADR behind
//!   it that a reject needs included.
//! - An accepted NPDU encodes back to the input, but for the reserved
//!   control bits, which the view drops; [`Npdu::encoded_len`] says how long
//!   that is, and the encoding decodes to an equal view. One octet less room
//!   is refused with `NoRoom`, with nothing written.
//! - Each accepted DADR and SADR fits a [`Mac`], and [`RemoteBroadcast::of`]
//!   agrees with itself across the one-station mark, as its docs say.
//! - [`RejectMessageToNetwork::decode`] reads exactly three octets, which it
//!   writes back unchanged, of the input and of an accepted payload.
//!
//! libFuzzer stands in for the rest of what a decoder of untrusted input
//! owes: no panic, no overflow (the target builds with debug assertions)
//! and no allocation past its limit.
//!
//! The seed inputs in `seeds/npdu_decode/` were harvested from the NPDUs the
//! `bacnet-npdu` and `bacnet-router-core` tests decode, or are built by the
//! `seeds` module; `cargo test`, which `fuzz.sh check` runs, replays every
//! one through [`check`].

use bacnet_npdu::{
    AddressField, DecodeError, EncodeError, MAX_MAC_LEN, Mac, Malformed, Npdu,
    RejectMessageToNetwork, RemoteBroadcast,
};

#[cfg(test)]
mod seeds;

/// The control octet's reserved bits, which the view doesn't keep.
const RESERVED_CONTROL: u8 = 0x50;

/// What decoding an input should give, field by field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome<'a> {
    /// An NPDU.
    Accepted {
        /// The control octet's expecting-reply bit.
        expecting_reply: bool,
        /// The control octet's two priority bits.
        priority: u8,
        /// DNET and DADR.
        destination: Option<(u16, &'a [u8])>,
        /// SNET and SADR.
        source: Option<(u16, &'a [u8])>,
        /// The hop count, 255 without a destination.
        hop_count: u8,
        /// The message type octet.
        message_type: Option<u8>,
        /// A proprietary message's vendor ID.
        vendor_id: Option<u16>,
        /// Where the payload starts.
        payload_offset: usize,
    },
    /// A DLEN or SLEN past [`MAX_MAC_LEN`].
    TooLong {
        /// Whether it is the DLEN.
        destination: bool,
        /// The length octet.
        length: u8,
        /// The DNET, when there is one.
        dnet: Option<u16>,
        /// The SNET and SADR behind an over-long DADR.
        source: Option<(u16, &'a [u8])>,
    },
    /// Any other fault.
    Malformed(Fault),
}

/// The faults [`Malformed`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// The input ends inside a field.
    Truncated,
    /// Not protocol version 1.
    Version,
    /// DNET 0, or SNET 0 or 0xFFFF.
    ReservedNetwork,
    /// SLEN 0.
    EmptySource,
}

/// Runs every check on `input`.
pub fn check(input: &[u8]) {
    let decoded = Npdu::decode(input);
    assert_eq!(decoded, Npdu::decode_inline(input), "decode_inline differs");
    let expected = reference(input);
    assert_eq!(
        outcome(&decoded),
        expected,
        "{input:02x?}: decoded {decoded:?}"
    );
    if let Ok(npdu) = decoded {
        round_trip(input, &npdu);
        for address in [npdu.destination, npdu.source].into_iter().flatten() {
            let mac = Mac::from_slice(address.mac).expect("an accepted address fits a Mac");
            assert_eq!(mac.as_slice(), address.mac);
        }
        if let Some(destination) = npdu.destination {
            broadcast_forms(destination.mac);
        }
        reject_data(npdu.payload);
    }
    reject_data(input);
}

/// The crate's result in the harness's terms.
fn outcome<'a>(decoded: &Result<Npdu<'a>, DecodeError<'a>>) -> Outcome<'a> {
    match *decoded {
        Ok(npdu) => Outcome::Accepted {
            expecting_reply: npdu.expecting_reply,
            priority: npdu.priority.to_raw(),
            destination: npdu.destination.map(|a| (a.network, a.mac)),
            source: npdu.source.map(|a| (a.network, a.mac)),
            hop_count: npdu.hop_count,
            message_type: npdu.message_type.map(|kind| kind.to_raw()),
            vendor_id: npdu.vendor_id,
            payload_offset: npdu.payload_offset,
        },
        Err(DecodeError::AddressTooLong {
            field,
            length,
            dnet,
            source,
        }) => Outcome::TooLong {
            destination: field == AddressField::Destination,
            length,
            dnet,
            source: source.map(|a| (a.network, a.mac)),
        },
        Err(DecodeError::Malformed(fault)) => Outcome::Malformed(match fault {
            Malformed::Truncated => Fault::Truncated,
            Malformed::Version => Fault::Version,
            Malformed::ReservedNetwork => Fault::ReservedNetwork,
            Malformed::EmptySource => Fault::EmptySource,
            other => panic!("a fault the harness doesn't know: {other:?}"),
        }),
    }
}

/// A walk over the input in field order, written from the NPCI layout
/// without the crate's code: what decoding it should give.
pub fn reference(input: &[u8]) -> Outcome<'_> {
    use Outcome::Malformed as Bad;
    let (Some(&version), Some(&control)) = (input.first(), input.get(1)) else {
        return Bad(Fault::Truncated);
    };
    if version != 1 {
        return Bad(Fault::Version);
    }
    let has_destination = control & 0x20 != 0;
    let has_source = control & 0x08 != 0;
    let mut at = 2;

    let mut destination = None;
    if has_destination {
        let Some((dnet, length)) = network_and_length(input, at) else {
            return Bad(Fault::Truncated);
        };
        if dnet == 0 {
            return Bad(Fault::ReservedNetwork);
        }
        at += 3;
        if usize::from(length) > MAX_MAC_LEN {
            return Outcome::TooLong {
                destination: true,
                length,
                dnet: Some(dnet),
                source: if has_source {
                    source_behind(input, at + usize::from(length))
                } else {
                    None
                },
            };
        }
        let Some(mac) = input.get(at..at + usize::from(length)) else {
            return Bad(Fault::Truncated);
        };
        at += mac.len();
        destination = Some((dnet, mac));
    }

    let mut source = None;
    if has_source {
        let Some((snet, length)) = network_and_length(input, at) else {
            return Bad(Fault::Truncated);
        };
        if snet == 0 || snet == 0xFFFF {
            return Bad(Fault::ReservedNetwork);
        }
        at += 3;
        if length == 0 {
            return Bad(Fault::EmptySource);
        }
        if usize::from(length) > MAX_MAC_LEN {
            return Outcome::TooLong {
                destination: false,
                length,
                dnet: destination.map(|(dnet, _)| dnet),
                source: None,
            };
        }
        let Some(mac) = input.get(at..at + usize::from(length)) else {
            return Bad(Fault::Truncated);
        };
        at += mac.len();
        source = Some((snet, mac));
    }

    let mut hop_count = 255;
    if has_destination {
        let Some(&hops) = input.get(at) else {
            return Bad(Fault::Truncated);
        };
        hop_count = hops;
        at += 1;
    }

    let mut message_type = None;
    let mut vendor_id = None;
    if control & 0x80 != 0 {
        let Some(&kind) = input.get(at) else {
            return Bad(Fault::Truncated);
        };
        at += 1;
        if kind >= 0x80 {
            let Some(&[high, low]) = input.get(at..at + 2).and_then(|v| v.first_chunk()) else {
                return Bad(Fault::Truncated);
            };
            vendor_id = Some(u16::from_be_bytes([high, low]));
            at += 2;
        }
        message_type = Some(kind);
    }

    Outcome::Accepted {
        expecting_reply: control & 0x04 != 0,
        priority: control & 0x03,
        destination,
        source,
        hop_count,
        message_type,
        vendor_id,
        payload_offset: at,
    }
}

/// The network number and length octet at `at`.
fn network_and_length(input: &[u8], at: usize) -> Option<(u16, u8)> {
    let &[high, low, length] = input.get(at..at + 3)?.first_chunk()?;
    Some((u16::from_be_bytes([high, low]), length))
}

/// A complete, valid SNET and SADR at `at`.
fn source_behind(input: &[u8], at: usize) -> Option<(u16, &[u8])> {
    let (snet, length) = network_and_length(input, at)?;
    if snet == 0 || snet == 0xFFFF || length == 0 || usize::from(length) > MAX_MAC_LEN {
        return None;
    }
    let mac = input.get(at + 3..at + 3 + usize::from(length))?;
    Some((snet, mac))
}

/// An accepted NPDU against its encoding.
fn round_trip(input: &[u8], npdu: &Npdu<'_>) {
    assert_eq!(
        npdu.payload,
        &input[npdu.payload_offset..],
        "the payload is the rest of the input"
    );
    let length = npdu.encoded_len();
    assert_eq!(length, input.len(), "encoded_len of {npdu:?}");
    let mut wire = vec![0u8; length];
    assert_eq!(npdu.encode_into(&mut wire), Ok(length));
    let mut canonical = input.to_vec();
    canonical[1] &= !RESERVED_CONTROL;
    assert_eq!(wire, canonical, "{npdu:?} encodes to other octets");
    let again = Npdu::decode(&wire).expect("an encoded NPDU decodes");
    assert_eq!(&again, npdu, "an NPDU changed through its encoding");

    let mut short = vec![0xA5u8; length - 1];
    assert_eq!(
        npdu.encode_into(&mut short),
        Err(EncodeError::NoRoom {
            needed: length,
            available: length - 1
        })
    );
    assert!(
        short.iter().all(|&octet| octet == 0xA5),
        "a refused encode wrote"
    );
}

/// [`RemoteBroadcast::of`] with and without the one-station mark: the mark
/// can only take a form away, and takes away exactly the ones
/// `lifted_by_one_station` names.
fn broadcast_forms(mac: &[u8]) {
    let unmarked = RemoteBroadcast::of(mac, false);
    let marked = RemoteBroadcast::of(mac, true);
    match (unmarked, marked) {
        (Some(form), Some(again)) => {
            assert_eq!(form, again);
            assert!(!form.lifted_by_one_station(), "{form:?} survived the mark");
        }
        (Some(form), None) => assert!(form.lifted_by_one_station(), "{form:?} was lifted"),
        (None, Some(form)) => panic!("the mark made {mac:02x?} a broadcast, {form:?}"),
        (None, None) => {}
    }
}

/// A reject's data: exactly three octets, written back as they came.
fn reject_data(data: &[u8]) {
    match RejectMessageToNetwork::decode(data) {
        Ok(reject) => {
            assert_eq!(data.len(), RejectMessageToNetwork::LEN);
            assert_eq!(reject.to_bytes().as_slice(), data);
        }
        Err(error) => {
            assert_ne!(data.len(), RejectMessageToNetwork::LEN);
            assert_eq!(error.length, data.len());
        }
    }
}
