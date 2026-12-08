//! A frame decoded into a tree of fields, each with the octets it came
//! from: the capture screen's decode tree, and the range its hex view
//! highlights for the selected field.
//!
//! Only the frame the user selects is decoded this far. Offsets come from
//! the codecs' own views where they give them (the BVLL and NPDU slices,
//! the NPDU's `payload_offset`) and otherwise from the fixed layout of each
//! header: Clause 9.3 for MS/TP, Annex J.2 and U.2 for the BVLLs, Annex
//! AB.2 for BVLC-SC, Clause 6.2 for the NPCI and Clause 20.1 for the APDU
//! headers. The common services' parameters are named field by field
//! (`service`); any other's, and any a decoder refuses, are walked tag by
//! tag (Clause 20.2) with the shared tag reader (`tag_walk`), which marks
//! where malformed tags stop it.

use std::ops::Range;

use bacnet_encoding::apdu::{Apdu, decode_apdu};
use bacnet_npdu::{NetworkPriority, Npdu as NpduView};
use bacnet_types::primitives::PropertyValue;
use bytes::Bytes;

use crate::format::{Floats, float_text};
use crate::octets::hex_upper;

use crate::decode::frame::{Framing, Link, MstpExtent, Npdu, kebab, link_details};
use bacnet_bip_codec::BvlcFunction;
use bacnet_bip_codec::ipv6::Bvlc6Function;
use bacnet_sc_codec::ScFunction;

#[path = "service.rs"]
mod service;

#[path = "tag_walk.rs"]
mod tag_walk;

use service::Params;

/// One decoded field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    /// What it is and holds, such as `Invoke ID: 7`.
    pub label: String,
    /// The octets of the frame it came from; empty when it has none of its
    /// own.
    pub range: Range<usize>,
    /// Its parts.
    pub children: Vec<Field>,
    /// The label quotes a character string from the frame: text whoever
    /// sent it chose, which a front end shows as data.
    pub device_text: bool,
}

impl Field {
    fn leaf(label: impl Into<String>, range: Range<usize>) -> Self {
        Self {
            label: label.into(),
            range,
            children: Vec::new(),
            device_text: false,
        }
    }

    fn node(label: impl Into<String>, range: Range<usize>, children: Vec<Self>) -> Self {
        Self {
            label: label.into(),
            range,
            children,
            device_text: false,
        }
    }

    /// Point this field and its parts at `range` instead: for an NPDU
    /// decoded out of COBS-encoded data, whose octets aren't the wire's.
    fn relocate(&mut self, range: &Range<usize>) {
        self.range = range.clone();
        for child in &mut self.children {
            child.relocate(range);
        }
    }
}

/// Decode `frame` into its fields, link layer first.
pub fn decode_tree(framing: Framing, frame: &[u8]) -> Vec<Field> {
    let (link, extent) = link_details(framing, frame);
    let npdu_start = match &link.npdu {
        Some(Npdu::At(range)) => range.start,
        Some(Npdu::Encoded { wire, .. }) => wire.start,
        None => frame.len(),
    };
    let mut fields = vec![match framing {
        Framing::Bip => bvll(frame, npdu_start, &link),
        Framing::Bip6 => bvll6(frame, npdu_start, &link),
        Framing::Sc => sc(frame, npdu_start, &link),
        Framing::Mstp => mstp(frame, &link, extent),
    }];
    match link.npdu {
        // `link_details` gives only ranges inside the frame.
        Some(Npdu::At(range)) => {
            if let Some(octets) = frame.get(range.clone()) {
                fields.extend(npdu(octets, range.start));
            }
        }
        Some(Npdu::Encoded { wire, data }) => {
            let mut decoded = npdu(&data, 0);
            for field in &mut decoded {
                field.relocate(&wire);
            }
            fields.extend(decoded);
        }
        None => {}
    }
    fields
}

/// An NPDU given without its link, decoded into its fields: the NPCI,
/// then a network message or the APDU. Ranges are offsets in `npdu`.
pub fn decode_npdu_tree(npdu_octets: &[u8]) -> Vec<Field> {
    npdu(npdu_octets, 0)
}

/// An APDU given on its own, decoded into its fields: the header, then
/// the service parameters, named field by field for the common services
/// and otherwise tag by tag. Ranges are offsets in `apdu`.
pub fn decode_apdu_tree(apdu_octets: &[u8]) -> Field {
    apdu(apdu_octets, 0)
}

/// What a function octet is called: the link's name for an assigned code;
/// otherwise `unassigned`, or `withdrawn` for a code the 2020 standard once
/// gave a function and has since removed. The summary's `parse_error` keeps
/// the number either way.
///
/// The withdrawn ones: B/IPv6 0x0B, which Table U-1 lists as removed, and
/// B/IP 0x0C, the code of Annex J.2.13, now a deleted clause (J.2.1 to
/// J.2.12 define 0x00 to 0x0B in order; the 2020 text doesn't print the
/// deleted clause's code). BACnet/SC's Table AB-1 has none.
fn function(link: &Link, assigned: bool, withdrawn: bool) -> &str {
    match (assigned, withdrawn) {
        (true, _) => &link.name,
        (false, true) => "withdrawn",
        (false, false) => "unassigned",
    }
}

/// The link header's node, with the problem the link reported last.
fn header(name: String, range: Range<usize>, mut kids: Vec<Field>, link: &Link) -> Field {
    if let Some(problem) = &link.problem {
        kids.push(Field::leaf(problem.clone(), range.clone()));
    }
    Field::node(name, range, kids)
}

fn bvll(frame: &[u8], npdu_start: usize, link: &Link) -> Field {
    let mut kids = Vec::new();
    if let Some(&[kind, code, high, low]) = frame.first_chunk() {
        kids.push(Field::leaf(format!("Type: 0x{kind:02X} (B/IP)"), 0..1));
        kids.push(Field::leaf(
            format!(
                "Function: {} (0x{code:02X})",
                function(
                    link,
                    BvlcFunction::from_raw(code).is_defined(),
                    code == 0x0C
                ),
            ),
            1..2,
        ));
        let length = u16::from_be_bytes([high, low]);
        kids.push(Field::leaf(format!("Length: {length}"), 2..4));
        // What follows the header up to the NPDU, which starts inside the
        // frame or, with none, at its end.
        let rest = frame.get(4..npdu_start.max(4)).unwrap_or_default();
        match (code, rest) {
            (0x04, [a, b, c, d, hi, lo, ..]) => kids.push(Field::leaf(
                format!(
                    "Original source: {a}.{b}.{c}.{d}:{}",
                    u16::from_be_bytes([*hi, *lo])
                ),
                4..10,
            )),
            (0x00, [hi, lo]) => {
                let code = u16::from_be_bytes([*hi, *lo]);
                let name = bacnet_bip_codec::BvlcResultCode::from_raw(code);
                kids.push(Field::leaf(
                    format!("Result code: {} (0x{code:04X})", kebab(name)),
                    4..6,
                ));
                // The code says it all.
                return Field::node(format!("BVLL: {}", link.name), 0..npdu_start, kids);
            }
            (0x05, [hi, lo]) => kids.push(Field::leaf(
                format!("Time-to-live: {} s", u16::from_be_bytes([*hi, *lo])),
                4..6,
            )),
            (_, []) => {}
            (_, rest) => kids.push(Field::leaf(
                format!("Payload: {} octets", rest.len()),
                4..npdu_start,
            )),
        }
    }
    header(format!("BVLL: {}", link.name), 0..npdu_start, kids, link)
}

fn bvll6(frame: &[u8], npdu_start: usize, link: &Link) -> Field {
    let mut kids = Vec::new();
    if let Some(&[kind, code, high, low]) = frame.first_chunk() {
        kids.push(Field::leaf(format!("Type: 0x{kind:02X} (B/IPv6)"), 0..1));
        kids.push(Field::leaf(
            format!(
                "Function: {} (0x{code:02X})",
                function(
                    link,
                    Bvlc6Function::from_raw(code).is_defined(),
                    code == 0x0B
                ),
            ),
            1..2,
        ));
        let length = u16::from_be_bytes([high, low]);
        kids.push(Field::leaf(format!("Length: {length}"), 2..4));
    }
    if let (Some(source), true) = (&link.source, frame.len() >= 7) {
        kids.push(Field::leaf(format!("Source VMAC: {source}"), 4..7));
    }
    if let (Some(destination), true) = (&link.destination, frame.len() >= 10) {
        kids.push(Field::leaf(
            format!("Destination VMAC: {destination}"),
            7..10,
        ));
    }
    let used = kids.last().map_or(4, |field| field.range.end);
    if let Some(octets) = npdu_start.checked_sub(used).filter(|&octets| octets > 0) {
        kids.push(Field::leaf(
            format!("Function data: {octets} octets"),
            used..npdu_start,
        ));
    }
    header(format!("BVLL6: {}", link.name), 0..npdu_start, kids, link)
}

fn sc(frame: &[u8], npdu_start: usize, link: &Link) -> Field {
    let mut kids = Vec::new();
    if let Some(&[code, control, high, low]) = frame.first_chunk() {
        kids.push(Field::leaf(
            format!(
                "Function: {} (0x{code:02X})",
                function(
                    link,
                    !matches!(ScFunction::from_raw(code), ScFunction::Unknown(_)),
                    false
                ),
            ),
            0..1,
        ));
        let flags: Vec<&str> = [
            (0x08, "originating VMAC"),
            (0x04, "destination VMAC"),
            (0x02, "destination options"),
            (0x01, "data options"),
        ]
        .iter()
        .filter(|(bit, _)| control & bit != 0)
        .map(|(_, name)| *name)
        .collect();
        kids.push(Field::leaf(
            format!("Control: 0x{control:02X} ({})", flags.join(", ")),
            1..2,
        ));
        let id = u16::from_be_bytes([high, low]);
        kids.push(Field::leaf(format!("Message ID: {id}"), 2..4));
        // Each VMAC is 6 octets, and there are at most two.
        let mut at = 4usize;
        for (bit, name, vmac) in [
            (0x08, "Originating VMAC", &link.source),
            (0x04, "Destination VMAC", &link.destination),
        ] {
            if let (true, Some(vmac)) = (control & bit != 0, vmac) {
                let end = at.saturating_add(6);
                kids.push(Field::leaf(format!("{name}: {vmac}"), at..end));
                at = end;
            }
        }
        let payload = if link.npdu.is_some() {
            npdu_start
        } else {
            frame.len()
        };
        let after = payload.checked_sub(at).filter(|&octets| octets > 0);
        if control & 0x03 != 0 && link.npdu.is_some() && npdu_start > at {
            kids.push(Field::leaf("Header options", at..npdu_start));
        } else if let Some(octets) = after {
            kids.push(Field::leaf(
                format!("Options and payload: {octets} octets"),
                at..payload,
            ));
        }
    }
    header(format!("BVLC-SC: {}", link.name), 0..npdu_start, kids, link)
}

fn mstp(frame: &[u8], link: &Link, extent: Option<MstpExtent>) -> Field {
    let mut kids = Vec::new();
    if let Some(&[_, _, kind, destination, source, high, low, header_crc]) = frame.first_chunk() {
        let length = usize::from(u16::from_be_bytes([high, low]));
        kids.push(Field::leaf("Preamble: 55 FF", 0..2));
        kids.push(Field::leaf(
            format!("Frame type: {} ({kind})", link.name),
            2..3,
        ));
        kids.push(Field::leaf(format!("Destination: {destination}"), 3..4));
        kids.push(Field::leaf(format!("Source: {source}"), 4..5));
        kids.push(Field::leaf(format!("Length: {length}"), 5..7));
        kids.push(Field::leaf(format!("Header CRC: {header_crc:02X}"), 7..8));
        // The data check's value depends on the data, a hidden password
        // included, so the field says only whether the check passed; its
        // span leads to the received octets. A frame whose data failed keeps
        // its Data and CRC fields, with nothing decoded beneath them.
        if let Some(extent) = extent.filter(|_| length > 0) {
            let (crc, width) = if (32..128).contains(&kind) {
                ("Encoded CRC-32K", 5)
            } else {
                ("Data CRC", 2)
            };
            let status = if extent.data_valid {
                "valid"
            } else {
                "mismatch"
            };
            // A frame with data spans at least 8 header octets, one of data
            // and its check, so both subtractions hold; a failed one leaves
            // the two fields out.
            if let Some(end) = extent.end.checked_sub(width)
                && let Some(octets) = end.checked_sub(8)
            {
                kids.push(Field::leaf(format!("Data: {octets} octets"), 8..end));
                kids.push(Field::leaf(format!("{crc}: {status}"), end..extent.end));
            }
        }
    }
    let end = extent.map_or(frame.len(), |extent| extent.end);
    header(format!("MS/TP: {}", link.name), 0..end, kids, link)
}

/// `range`, offsets in octets that start at `base` in the frame, as offsets
/// in the frame. Both are offsets in one input, so the sums can't overflow.
fn shift(base: usize, range: Range<usize>) -> Range<usize> {
    base.saturating_add(range.start)..base.saturating_add(range.end)
}

/// The NPCI and what follows it: a network message, or the APDU.
fn npdu(npdu: &[u8], base: usize) -> Vec<Field> {
    let at = |range: Range<usize>| shift(base, range);
    let view = match NpduView::decode(npdu) {
        Ok(view) => view,
        Err(error) => {
            return vec![Field::leaf(
                format!("NPDU: malformed ({error})"),
                at(0..npdu.len()),
            )];
        }
    };
    // The view has read both octets.
    let version = npdu.first().copied().unwrap_or_default();
    let control = npdu.get(1).copied().unwrap_or_default();
    let mut flags = Vec::new();
    for (bit, name) in [
        (0x80, "network message"),
        (0x20, "DNET"),
        (0x08, "SNET"),
        (0x04, "expecting reply"),
    ] {
        if control & bit != 0 {
            flags.push(name.to_string());
        }
    }
    let priority = match view.priority {
        NetworkPriority::Normal => "normal",
        NetworkPriority::Urgent => "urgent",
        NetworkPriority::CriticalEquipment => "critical-equipment",
        NetworkPriority::LifeSafety => "life-safety",
    };
    flags.push(format!("priority {priority}"));
    let mut kids = vec![
        Field::leaf(format!("Version: {version}"), at(0..1)),
        Field::leaf(
            format!("Control: 0x{control:02X} ({})", flags.join(", ")),
            at(1..2),
        ),
    ];
    // The fields after the control octet, in their order on the wire: each
    // call takes the next `octets` octets.
    let mut pos = 2usize;
    let mut next = |octets: usize| {
        let start = pos;
        pos = pos.saturating_add(octets);
        at(start..pos)
    };
    for (name, address) in [("D", view.destination), ("S", view.source)] {
        if let Some(address) = address {
            let len = address.mac.len();
            kids.push(Field::leaf(
                format!("{name}NET: {}", address.network),
                next(2),
            ));
            kids.push(Field::leaf(format!("{name}LEN: {len}"), next(1)));
            if len > 0 {
                kids.push(Field::leaf(
                    format!("{name}ADR: {}", hex_upper(address.mac)),
                    next(len),
                ));
            }
        }
    }
    if view.destination.is_some() {
        kids.push(Field::leaf(
            format!("Hop count: {}", view.hop_count),
            next(1),
        ));
    }
    if let Some(kind) = view.message_type {
        kids.push(Field::leaf(
            format!("Message type: {}", kebab(kind)),
            next(1),
        ));
        if let Some(vendor) = view.vendor_id {
            kids.push(Field::leaf(format!("Vendor ID: {vendor}"), next(2)));
        }
    }
    let payload = view.payload_offset;
    let mut fields = vec![Field::node("NPDU", at(0..payload), kids)];
    let rest = at(payload..npdu.len());
    match view.message_type {
        Some(kind) if !view.payload.is_empty() => fields.push(Field::leaf(
            format!("{}: {} octets", kebab(kind), view.payload.len()),
            rest,
        )),
        Some(_) => {}
        None if view.payload.is_empty() => {}
        None => fields.push(apdu(view.payload, rest.start)),
    }
    fields
}

const PDU_NAMES: [&str; 8] = [
    "Confirmed-Request",
    "Unconfirmed-Request",
    "Simple-ACK",
    "Complex-ACK",
    "Segment-ACK",
    "Error",
    "Reject",
    "Abort",
];

/// The APDU header, field by field, then its parameters: named for the
/// common services, as tags otherwise.
fn apdu(apdu: &[u8], base: usize) -> Field {
    let at = |range: Range<usize>| shift(base, range);
    let whole = at(0..apdu.len());
    let decoded = match decode_apdu(Bytes::copy_from_slice(apdu)) {
        Ok(decoded) => decoded,
        Err(error) => return Field::leaf(format!("APDU: malformed ({error})"), whole),
    };
    // The decoder has read the first octet, whose high nibble is one of the
    // eight PDU types.
    let first = apdu.first().copied().unwrap_or_default();
    let kind = PDU_NAMES
        .get(usize::from(first >> 4))
        .copied()
        .unwrap_or_default();
    let mut kids = vec![Field::leaf(
        format!("PDU type: {kind} (flags 0x{:X})", first & 0x0F),
        at(0..1),
    )];
    let mut leaf = |label: String, range: Range<usize>| kids.push(Field::leaf(label, at(range)));
    let segmented = first & 0x08 != 0;
    let (service, params, extra, named) = match &decoded {
        Apdu::ConfirmedRequest(request) => {
            let segments = request
                .max_segments
                .map_or_else(|| "unspecified".to_string(), |n| n.to_string());
            leaf(
                format!(
                    "Max segments: {segments}, max APDU: {}",
                    request.max_apdu_length
                ),
                1..2,
            );
            leaf(format!("Invoke ID: {}", request.invoke_id), 2..3);
            // A segment's sequence number and proposed window size, which
            // the decoder reads exactly when the segmented flag is set,
            // come before the service choice.
            let (choice, params) = match (request.sequence_number, request.proposed_window_size) {
                (Some(sequence), Some(window)) => {
                    leaf(format!("Sequence number: {sequence}"), 3..4);
                    leaf(format!("Proposed window size: {window}"), 4..5);
                    (5..6, 6)
                }
                _ => (3..4, 4),
            };
            leaf(
                format!("Service: {}", kebab(request.service_choice)),
                choice,
            );
            let named = Params::Request(request.service_choice);
            (kebab(request.service_choice), params, None, Some(named))
        }
        Apdu::UnconfirmedRequest(request) => {
            leaf(format!("Service: {}", kebab(request.service_choice)), 1..2);
            let named = Params::Unconfirmed(request.service_choice);
            (kebab(request.service_choice), 2, None, Some(named))
        }
        Apdu::SimpleAck(ack) => {
            leaf(format!("Invoke ID: {}", ack.invoke_id), 1..2);
            leaf(format!("Service: {}", kebab(ack.service_choice)), 2..3);
            (kebab(ack.service_choice), 3, None, None)
        }
        Apdu::ComplexAck(ack) => {
            leaf(format!("Invoke ID: {}", ack.invoke_id), 1..2);
            let (choice, params) = match (ack.sequence_number, ack.proposed_window_size) {
                (Some(sequence), Some(window)) => {
                    leaf(format!("Sequence number: {sequence}"), 2..3);
                    leaf(format!("Proposed window size: {window}"), 3..4);
                    (4..5, 5)
                }
                _ => (2..3, 3),
            };
            leaf(format!("Service: {}", kebab(ack.service_choice)), choice);
            let named = Params::Ack(ack.service_choice);
            (kebab(ack.service_choice), params, None, Some(named))
        }
        Apdu::SegmentAck(ack) => {
            leaf(format!("Invoke ID: {}", ack.invoke_id), 1..2);
            leaf(format!("Sequence number: {}", ack.sequence_number), 2..3);
            leaf(
                format!("Actual window size: {}", ack.actual_window_size),
                3..4,
            );
            (String::new(), 4, None, None)
        }
        Apdu::Error(error) => {
            leaf(format!("Invoke ID: {}", error.invoke_id), 1..2);
            leaf(format!("Service: {}", kebab(error.service_choice)), 2..3);
            let problem = format!(
                "Error: {}:{}",
                kebab(error.error_class),
                kebab(error.error_code)
            );
            (kebab(error.service_choice), 3, Some(problem), None)
        }
        Apdu::Reject(reject) => {
            leaf(format!("Invoke ID: {}", reject.invoke_id), 1..2);
            leaf(
                format!("Reject reason: {}", kebab(reject.reject_reason)),
                2..3,
            );
            (String::new(), 3, None, None)
        }
        Apdu::Abort(abort) => {
            leaf(format!("Invoke ID: {}", abort.invoke_id), 1..2);
            leaf(format!("Abort reason: {}", kebab(abort.abort_reason)), 2..3);
            (String::new(), 3, None, None)
        }
    };
    let trailing = apdu.len().saturating_sub(params);
    if trailing > 0 && service.is_empty() && extra.is_none() {
        // A PDU with no parameters: whatever follows its header.
        kids.push(Field::leaf(
            format!("Trailing octets: {trailing}"),
            at(params..apdu.len()),
        ));
    } else if trailing > 0 {
        let label = extra.unwrap_or_else(|| format!("{service} parameters"));
        // A segment holds only part of the parameters; its sequence
        // number says whether it is the first.
        let segment = match &decoded {
            Apdu::ConfirmedRequest(request) => request.sequence_number,
            Apdu::ComplexAck(ack) => ack.sequence_number,
            _ => None,
        }
        .filter(|_| segmented);
        let fields = service::parameters(named, segment, apdu, base, params);
        kids.push(Field::node(label, at(params..apdu.len()), fields));
    }
    Field::node(format!("APDU: {kind}"), whole, kids)
}

const APPLICATION_TAGS: [&str; 13] = [
    "Null",
    "Boolean",
    "Unsigned",
    "Signed",
    "Real",
    "Double",
    "Octet string",
    "Character string",
    "Bit string",
    "Enumerated",
    "Date",
    "Time",
    "Object identifier",
];

/// An application value as the screen writes it: enumerations and object
/// types in kebab-case, an object as `analog-input 1`, and floats rounded
/// for display as the tree's named values are (`Floats::Display`).
fn value_text(value: &PropertyValue) -> String {
    match value {
        PropertyValue::Enumerated(n) => n.to_string(),
        PropertyValue::ObjectIdentifier(object) => {
            format!(
                "{} {}",
                kebab(object.object_type()),
                object.instance_number()
            )
        }
        PropertyValue::Real(v) => float_text(f64::from(*v), v.to_string(), Floats::Display),
        PropertyValue::Double(v) => float_text(*v, v.to_string(), Floats::Display),
        value => crate::format::format_property_value(value),
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
