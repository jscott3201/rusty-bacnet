use bacnet_encoding::primitives::encode_property_value;
use bacnet_ops::format::{Floats, StateTexts};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::PropertyValue;

use super::*;

fn encoded(values: &[PropertyValue]) -> Vec<u8> {
    let mut buf = BytesMut::new();
    for value in values {
        encode_property_value(&mut buf, value).unwrap();
    }
    buf.to_vec()
}

fn text(property: PropertyIdentifier, bytes: &[u8]) -> String {
    let texts = StateTexts::default();
    let format = ValueFormat::new(ObjectType::ANALOG_VALUE, &texts, Floats::Exact);
    value(&format, property, bytes)
}

const DESCRIPTION: PropertyIdentifier = PropertyIdentifier::DESCRIPTION;

/// One element: `first`, its tag's first octet, a two-octet extended
/// length, then `contents`.
fn element(first: u8, contents: &[u8]) -> Vec<u8> {
    let length = u16::try_from(contents.len()).unwrap().to_be_bytes();
    let mut bytes = vec![first, 0xFE, length[0], length[1]];
    bytes.extend_from_slice(contents);
    bytes
}

/// A CharacterString of `text`'s octets in character set `set`.
fn chars(set: u8, text: &[u8]) -> Vec<u8> {
    element(0x75, &[&[set], text].concat())
}

/// A value within the octets read shows whole, every digit kept; one
/// shown in more than [`MAX_TEXT`] characters is cut to them, its mark
/// first counting the characters kept.
#[test]
fn a_short_value_shows_whole_and_a_long_text_is_cut() {
    let real = encoded(&[PropertyValue::Real(72.123_46)]);
    assert_eq!(text(DESCRIPTION, &real), "72.12346");
    let long = encoded(&[PropertyValue::CharacterString("w".repeat(300))]);
    let shown = text(DESCRIPTION, &long);
    assert_eq!(shown.chars().count(), MAX_TEXT, "{shown}");
    assert!(
        shown.starts_with("(first 169 of 302 characters) \"www") && shown.ends_with("w…"),
        "{shown}"
    );
    let exact = "w".repeat(MAX_TEXT - 2);
    let bytes = encoded(&[PropertyValue::CharacterString(exact.clone())]);
    assert_eq!(text(DESCRIPTION, &bytes), format!("\"{exact}\""));
    let over = encoded(&[PropertyValue::CharacterString("w".repeat(MAX_TEXT - 1))]);
    let shown = text(DESCRIPTION, &over);
    assert!(
        shown.starts_with("(first 169 of 201 characters) \"www"),
        "{shown}"
    );
}

/// A list longer than the octets read shows its first elements, the
/// last whole one ending within them, after the mark.
#[test]
fn a_long_list_shows_its_first_elements() {
    let reals: Vec<_> = (0..200).map(|n| PropertyValue::Real(n as f32)).collect();
    let bytes = encoded(&reals);
    assert!(bytes.len() > MAX_READ);
    let shown = text(DESCRIPTION, &bytes);
    // Each REAL takes five octets: 102 of them end within 512.
    assert_eq!(head(&bytes).unwrap().1, 510);
    // The formatter's count is of the part read: the mark gives the whole.
    assert_eq!(
        shown,
        "(first 510 of 1000 octets) [0, 1, 2, 3, 4, 5, 6, 7, +94 more] (102 items)…"
    );
}

/// An element that ends at the last octet read is read; a value of
/// exactly that many octets is read whole.
#[test]
fn the_octets_read_end_at_max_read() {
    // 102 REALs and a two-octet Unsigned end at 512.
    let mut values: Vec<_> = (0..102).map(|n| PropertyValue::Real(n as f32)).collect();
    values.push(PropertyValue::Unsigned(5));
    let whole = encoded(&values);
    assert_eq!(whole.len(), MAX_READ);
    assert_eq!(head(&whole), None);
    let items = "[0, 1, 2, 3, 4, 5, 6, 7, +95 more] (103 items)";
    assert_eq!(text(DESCRIPTION, &whole), items);
    values.extend([PropertyValue::Real(1.0), PropertyValue::Real(2.0)]);
    let bytes = encoded(&values);
    assert_eq!(head(&bytes).unwrap().1, MAX_READ);
    assert_eq!(
        text(DESCRIPTION, &bytes),
        format!("(first 512 of 522 octets) {items}…")
    );
}

/// A constructed value is cut inside, its context tags closed, so the
/// shown part is still tagged data: one opening tag around a thousand
/// Doubles shows as that tag around its first, never formatted whole.
#[test]
fn a_cut_inside_a_constructed_value_closes_its_tags() {
    let mut bytes = vec![0x3E];
    for _ in 0..1_000 {
        bytes.extend([0x55, 0x08, 0, 0, 0, 0, 0, 0, 0, 1]);
    }
    bytes.push(0x3F);
    let (head, end) = head(&bytes).unwrap();
    assert_eq!(end, 1 + 51 * 10);
    assert_eq!(head.len(), 1 + 51 * 10 + 1, "{head:02x?}");
    assert_eq!((head[0], head[head.len() - 1]), (0x3E, 0x3F));
    let shown = text(DESCRIPTION, &bytes);
    assert!(
        shown.starts_with("(first 511 of 10002 octets) [3] (0.000"),
        "{shown}"
    );
    assert_eq!(shown.chars().count(), MAX_TEXT);
}

/// An application boolean is all tag: a list of them and REALs is cut
/// after the last whole element, never inside a REAL.
#[test]
fn a_boolean_has_no_contents() {
    let mut values = Vec::new();
    for n in 0..150 {
        values.push(PropertyValue::Boolean(true));
        values.push(PropertyValue::Real(n as f32));
    }
    let bytes = encoded(&values);
    // Each pair takes six octets: 85 of them, then one more true.
    assert_eq!(head(&bytes).unwrap().1, 85 * 6 + 1);
}

/// A string running past the octets read shows its first characters,
/// never part of one: UTF-8 stops before a character the cut would split,
/// UCS-2 at a whole pair of octets, ISO 8859-1 and an OctetString where
/// the octets read end.
#[test]
fn a_long_string_shows_its_first_characters() {
    let w = chars(charset::UTF8, &[b'w'; 600]);
    // Its tag takes four octets and its set one: 507 characters are read.
    assert_eq!(head(&w).unwrap().1, MAX_READ);
    let shown = text(DESCRIPTION, &w);
    assert!(
        shown.starts_with("(first 512 of 605 octets) \"www"),
        "{shown}"
    );
    assert_eq!(shown.chars().count(), MAX_TEXT, "{shown}");
    // Two octets each: the 254th would be cut at its first.
    let e = chars(charset::UTF8, "é".repeat(300).as_bytes());
    assert_eq!(head(&e).unwrap().1, MAX_READ - 1);
    let shown = text(DESCRIPTION, &e);
    assert!(
        shown.starts_with("(first 511 of 605 octets) \"éé"),
        "{shown}"
    );
    let ucs2 = chars(charset::UCS2, &[0, b'w'].repeat(300));
    assert_eq!(head(&ucs2).unwrap().1, MAX_READ - 1);
    let shown = text(DESCRIPTION, &ucs2);
    assert!(
        shown.starts_with("(first 511 of 605 octets) \"www"),
        "{shown}"
    );
    let latin = chars(charset::ISO_8859_1, &[0xE9; 600]);
    let shown = text(DESCRIPTION, &latin);
    assert!(
        shown.starts_with("(first 512 of 605 octets) \"ééé"),
        "{shown}"
    );
    let octets = element(0x65, &[7; 600]);
    let shown = text(DESCRIPTION, &octets);
    assert!(
        shown.starts_with("(first 512 of 604 octets) 0x0707"),
        "{shown}"
    );
}

/// A string after a list is read only from its first character: with
/// room for its set and one character it shows that one; with room for
/// its set alone it is left out. An OctetString shows from one octet.
#[test]
fn a_string_after_a_list_shows_from_its_first_character() {
    let reals: Vec<_> = (0..101).map(|n| PropertyValue::Real(n as f32)).collect();
    let after = |between: PropertyValue, string: Vec<u8>| {
        let mut bytes = encoded(&reals);
        bytes.extend(encoded(&[between]));
        bytes.extend(string);
        head(&bytes).unwrap().1
    };
    let w = || chars(charset::UTF8, &[b'w'; 600]);
    let octets = || element(0x65, &[7; 600]);
    // 505 octets of REALs, one, two or three more, then a four-octet tag.
    assert_eq!(after(PropertyValue::Boolean(true), w()), MAX_READ);
    assert_eq!(after(PropertyValue::Unsigned(5), w()), 507);
    assert_eq!(after(PropertyValue::Unsigned(5), octets()), MAX_READ);
    assert_eq!(after(PropertyValue::Unsigned(300), octets()), 508);
}

/// A string whose tag's header straddles the octets read, or starts just
/// after them, is left out whole: the part read ends at the element
/// before it, wherever in its header the limit falls, and nothing of the
/// string shows (#2993).
#[test]
fn a_string_tag_straddling_the_limit_is_left_out() {
    use PropertyValue::{Boolean, Unsigned};
    let reals: Vec<_> = (0..101).map(|n| PropertyValue::Real(n as f32)).collect();
    // 505 octets of REALs, then values ending at 509, 511 and 512, where
    // the string's four-octet header starts.
    let cases = [
        (vec![Unsigned(70_000)], 509),
        (vec![Unsigned(5), Unsigned(300), Boolean(true)], 511),
        (vec![Unsigned(70_000), Unsigned(300)], 512),
    ];
    for (between, end) in cases {
        let mut bytes = encoded(&reals);
        bytes.extend(encoded(&between));
        assert_eq!(bytes.len(), end);
        bytes.extend(chars(charset::UTF8, &[b'w'; 600]));
        assert_eq!(head(&bytes).unwrap().1, end, "{between:?}");
        let shown = text(DESCRIPTION, &bytes);
        let mark = format!("(first {end} of {} octets) [0, 1, 2", bytes.len());
        assert!(shown.starts_with(&mark), "{shown}");
        assert!(!shown.contains('w'), "{shown}");
    }
}

/// A first element running past the octets read that is no string the
/// formatter converts shows only its size: a BitString, a context-tagged
/// string, a character set it doesn't convert, and UTF-8 that isn't.
#[test]
fn a_first_element_too_long_shows_its_size() {
    let bits = [&[0][..], &[0xFF; 600]].concat();
    let context = [&[charset::UTF8][..], &[b'w'; 600]].concat();
    let not_utf8 = [&[b'w', 0xFF][..], &[b'w'; 598]].concat();
    for bytes in [
        element(0x85, &bits),
        element(0x7D, &context),
        chars(charset::UCS4, &[0; 600]),
        chars(charset::UTF8, &not_utf8),
    ] {
        let size = bytes.len();
        assert_eq!(
            text(DESCRIPTION, &bytes),
            format!("({size} octets, too long to show)")
        );
    }
}

/// Two values shown alike differ unseen only if their bytes differ; ones
/// a zero width joiner apart, which draws nothing, are shown alike.
#[test]
fn values_shown_alike_can_differ_unseen() {
    let stored = |bytes: Vec<u8>, text: &str| Stored {
        bytes,
        text: text.into(),
    };
    let cut = |text: &str| text.chars().take(3).collect::<String>();
    let (a, b) = (stored(vec![1], "abcd"), stored(vec![2], "abce"));
    assert!(differs_unshown(&a, &b, cut));
    assert!(!differs_unshown(&a, &b, str::to_owned));
    assert!(!differs_unshown(&a, &stored(vec![1], "abce"), cut));
    let joined = stored(vec![3], "abc\u{200d}d");
    assert!(differs_unshown(&a, &joined, str::to_owned));
    assert!(!differs_unshown(&b, &joined, str::to_owned));
}
