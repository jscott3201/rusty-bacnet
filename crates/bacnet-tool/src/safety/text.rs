//! A value's text as the ledger keeps and shows it (#2985): made from its
//! bytes by the value formatter, from no more than [`MAX_READ`] of them,
//! and no longer than [`MAX_TEXT`] characters, a cut marked `…`.
//!
//! A value can run to megabytes, and the formatter can write many times
//! its octets as text (a Double's exact digits run to hundreds of
//! characters for nine octets). So the octets are cut before they are
//! formatted, not the text after: a value costs at most [`MAX_READ`]
//! octets' worth of formatting, whatever its size. Every value text the
//! ledger keeps is made here, by the planner, a fold and a load alike.

use bacnet_encoding::tags::{TagClass, app_tag, decode_tag, encode_closing_tag};
use bacnet_ops::format::ValueFormat;
use bacnet_types::enums::PropertyIdentifier;
use bytes::BytesMut;

/// The longest text kept or shown for a value, in characters, the cut
/// mark included. The TUI and MCP's confirmation cut it further, to 80.
pub const MAX_TEXT: usize = 200;

/// The most octets of a value read for its text: room for the first
/// elements of a list or array, and for any one value the formatter shows
/// in [`MAX_TEXT`] characters or fewer.
pub const MAX_READ: usize = 512;

/// `bytes`, a value of `property`, as text by `format`. A value of more
/// than [`MAX_READ`] octets shows as its elements up to the last that ends
/// within them (each context tag still open there closed), then `…` and
/// how many of its octets those are, since what the formatter says of the
/// part (a list's count of items, say) is said of the part only; one
/// whose first element runs past them shows only its size. The text is
/// cut to [`MAX_TEXT`] characters.
pub fn value(format: &ValueFormat<'_>, property: PropertyIdentifier, bytes: &[u8]) -> String {
    match head(bytes) {
        None => capped(format.value(property, bytes), ""),
        Some((_, 0)) => format!("({} octets, too long to show)", bytes.len()),
        Some((head, end)) => {
            let read = format!(" (the first {end} of {} octets)", bytes.len());
            capped(format.value(property, &head), &read)
        }
    }
}

/// `bytes` cut after the last element that ends within [`MAX_READ`] octets,
/// with a closing tag for each context tag still open there, and where in
/// `bytes` the cut is; `None` when the whole value is within them. Only
/// the tags' headers are read, and only so far.
fn head(bytes: &[u8]) -> Option<(Vec<u8>, usize)> {
    if bytes.len() <= MAX_READ {
        return None;
    }
    let mut open = Vec::new();
    let mut end = 0;
    while let Ok((tag, content)) = decode_tag(bytes, end) {
        // An application boolean keeps its value in the tag; a context
        // tag that opens or closes has no contents.
        let bare = tag.is_opening
            || tag.is_closing
            || (tag.class == TagClass::Application && tag.number == app_tag::BOOLEAN);
        let next = if bare {
            content
        } else {
            content.saturating_add(usize::try_from(tag.length).unwrap_or(usize::MAX))
        };
        if next > MAX_READ {
            break;
        }
        if tag.is_opening {
            open.push(tag.number);
        } else if tag.is_closing {
            open.pop();
        }
        end = next;
    }
    let mut head = BytesMut::from(&bytes[..end]);
    for number in open.into_iter().rev() {
        encode_closing_tag(&mut head, number);
    }
    Some((head.to_vec(), end))
}

/// `text` cut to [`MAX_TEXT`] characters, `…` marking the cut. `read` is
/// what follows the mark for a value cut already (how much of it was
/// read), which takes the mark whatever the text's length; empty for one
/// read whole.
fn capped(mut text: String, read: &str) -> String {
    let room = MAX_TEXT - read.chars().count();
    if !read.is_empty() || text.chars().nth(room).is_some() {
        if let Some((at, _)) = text.char_indices().nth(room - 1) {
            text.truncate(at);
        }
        text.push('…');
        text.push_str(read);
    }
    text
}

#[cfg(test)]
mod tests {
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

    /// A value within the octets read shows whole, every digit kept; one
    /// shown in more than [`MAX_TEXT`] characters is cut to them, marked.
    #[test]
    fn a_short_value_shows_whole_and_a_long_text_is_cut() {
        let real = encoded(&[PropertyValue::Real(72.123_46)]);
        assert_eq!(text(DESCRIPTION, &real), "72.12346");
        let long = encoded(&[PropertyValue::CharacterString("w".repeat(300))]);
        let shown = text(DESCRIPTION, &long);
        assert_eq!(shown.chars().count(), MAX_TEXT, "{shown}");
        assert!(
            shown.starts_with("\"www") && shown.ends_with('…'),
            "{shown}"
        );
        let exact = encoded(&[PropertyValue::CharacterString("w".repeat(MAX_TEXT - 2))]);
        assert_eq!(text(DESCRIPTION, &exact).chars().count(), MAX_TEXT);
        assert!(!text(DESCRIPTION, &exact).ends_with('…'));
    }

    /// A list longer than the octets read shows its first elements, the
    /// last whole one ending within them, then `…`.
    #[test]
    fn a_long_list_shows_its_first_elements() {
        let reals: Vec<_> = (0..200).map(|n| PropertyValue::Real(n as f32)).collect();
        let bytes = encoded(&reals);
        assert!(bytes.len() > MAX_READ);
        let shown = text(DESCRIPTION, &bytes);
        // Each REAL takes five octets: 102 of them end within 512.
        assert_eq!(head(&bytes).unwrap().1, 510);
        assert!(shown.starts_with("[0, 1, 2, 3"), "{shown}");
        assert!(
            shown.ends_with("… (the first 510 of 1000 octets)"),
            "{shown}"
        );
        assert!(shown.chars().count() <= MAX_TEXT);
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
        assert!(shown.starts_with("[3] (0.000"), "{shown}");
        assert!(
            shown.ends_with("… (the first 511 of 10002 octets)"),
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

    /// A value whose first element runs past the octets read shows its
    /// size, never a part of that element formatted as something else.
    #[test]
    fn a_first_element_too_long_shows_its_size() {
        let bytes = encoded(&[PropertyValue::OctetString(vec![7; 600])]);
        let size = bytes.len();
        assert_eq!(
            text(DESCRIPTION, &bytes),
            format!("({size} octets, too long to show)")
        );
    }
}
