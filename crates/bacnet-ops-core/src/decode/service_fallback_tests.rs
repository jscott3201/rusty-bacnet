//! The tag walk's fallbacks (#2074): a password-bearing request's segments
//! hidden, and every octet covered when the walk stops early.

use std::ops::Range;

use bacnet_encoding::tags::tree::MAX_TAG_TREE_NODES;

use super::super::{Field, decode_apdu_tree};
use super::tests::snapshot;

/// `text` as octets, spaces ignored.
fn octets(text: &str) -> Vec<u8> {
    let digits: String = text.split_whitespace().collect();
    (0..digits.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&digits[at..at + 2], 16).unwrap())
        .collect()
}

/// "hunter2" as a UTF-8 character string's content, as hex.
const SECRET: &str = "00 68756E74657232";

/// A segmented request: the first segment's parameters, which no decoder
/// reads whole, are one hidden leaf, and so is a later one's.
#[test]
fn segmented_password_requests_hide_the_password() {
    let cases = [
        // ReinitializeDevice, first segment (sequence 0, window 4).
        (
            format!("0E 05 01 00 04 14 0900 1D08 {SECRET}"),
            "\
reinitialize-device parameters @6..18
  Hidden: may hold a password @6..18",
        ),
        // DeviceCommunicationControl, first segment.
        (
            format!("0E 05 01 00 04 11 0900 1900 2D08 {SECRET}"),
            "\
device-communication-control parameters @6..20
  Hidden: may hold a password @6..20",
        ),
        // A later segment.
        (
            format!("0E 05 01 01 04 11 2D08 {SECRET}"),
            "\
device-communication-control parameters @6..16
  Segment data: 10 octets, hidden (may hold a password) @6..16",
        ),
    ];
    for (apdu, expected) in cases {
        assert_eq!(snapshot(&octets(&apdu)).trim_end(), expected, "{apdu}");
    }
}

/// A stray closing tag stops the walk with a leaf saying so, and a PDU
/// without parameters may carry octets after its header: either way every
/// octet is covered.
#[test]
fn octets_after_the_walk_stops_are_one_leaf() {
    let text = snapshot(&octets("10 03 0901 1C02000005 08 1F"));
    assert!(
        text.contains("\n  Tag walk stopped: closing tag [1] with no opening tag @10..11\n"),
        "{text}"
    );
    let reject = decode_apdu_tree(&octets("60 01 02 AABB"));
    let last = reject.children.last().unwrap();
    assert_eq!(
        (last.label.as_str(), last.range.clone()),
        ("Trailing octets: 2", 3..5)
    );
}

/// Every part of `field`, at every level, lies inside the field it is a
/// part of.
fn parts_inside(field: &Field) {
    for part in &field.children {
        let (outer, inner) = (&field.range, &part.range);
        assert!(
            outer.start <= inner.start && inner.start <= inner.end && inner.end <= outer.end,
            "{} {inner:?} isn't inside {} {outer:?}",
            part.label,
            field.label
        );
        parts_inside(part);
    }
}

/// A value its decoder reads whole, holding more elements than the walk's
/// bound, so the walk stops inside one of its members: the fields running
/// to the end of the octets end where the closing tag starts, the member's
/// as well as the leaf inside it (#2851).
#[test]
fn a_value_the_walk_stops_deep_inside_keeps_its_parts_inside_it() {
    // A ReadProperty-ACK of analog-value 1's priority-array whose value
    // is a constructed [0] holding nothing but Nulls.
    let mut apdu = octets("30 01 0C 0C00800001 1957 3E 0E");
    apdu.extend(std::iter::repeat_n(0x00, MAX_TAG_TREE_NODES));
    apdu.extend(octets("0F 3F"));
    let tree = decode_apdu_tree(&apdu);
    parts_inside(&tree);

    let closing = apdu.len() - 1;
    let params = tree.children.last().unwrap();
    let value = params.children.last().unwrap();
    assert!(value.label.starts_with("Value: "), "{}", value.label);
    assert_eq!(value.range.end, apdu.len());
    let member = value.children.last().unwrap();
    assert_eq!(member.label, "[0] opening");
    assert_eq!(member.range.end, closing);
    let stop = member.children.last().unwrap();
    assert!(
        stop.label.starts_with("Tag walk stopped: "),
        "{}",
        stop.label
    );
    assert_eq!(stop.range.end, closing);
}

/// Each of `fields` and their parts, at every level, in order: its label
/// and range.
fn ranges(fields: &[Field], out: &mut Vec<(String, Range<usize>)>) {
    for field in fields {
        out.push((field.label.clone(), field.range.clone()));
        ranges(&field.children, out);
    }
}

/// `end_by` cuts back every field and every part of one, not only the
/// chain of last parts. The walk builds no tree where a part before the
/// last runs past the closing tag (see `end_by`), so this one is built by
/// hand: a field and a part, each before the last, that run past it.
#[test]
fn every_field_ends_by_the_closing_tag_not_only_the_last() {
    let mut fields = vec![
        Field::leaf("inside", 0..4),
        Field::leaf("past, first", 1..11),
        Field::node(
            "[0] opening",
            2..12,
            vec![
                Field::leaf("past, before the last", 3..12),
                Field::node(
                    "[1] opening",
                    5..12,
                    vec![Field::leaf("deep", 6..11), Field::leaf("stop", 12..12)],
                ),
                Field::leaf("stop", 12..12),
            ],
        ),
    ];
    super::end_by(&mut fields, 10);

    let mut cut = Vec::new();
    ranges(&fields, &mut cut);
    let expected = [
        ("inside", 0..4),
        ("past, first", 1..10),
        ("[0] opening", 2..10),
        ("past, before the last", 3..10),
        ("[1] opening", 5..10),
        ("deep", 6..10),
        ("stop", 10..10),
        ("stop", 10..10),
    ];
    let expected: Vec<_> = expected
        .into_iter()
        .map(|(label, range)| (label.to_string(), range))
        .collect();
    assert_eq!(cut, expected);
    for field in &fields {
        parts_inside(field);
    }
}
