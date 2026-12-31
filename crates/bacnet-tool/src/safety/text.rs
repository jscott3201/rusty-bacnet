//! What a confirmation says of a preview ([`confirmation`], #2979), and a
//! value's text as the ledger keeps and shows it (#2985): made from its
//! bytes by the value formatter, from no more than [`MAX_READ`] of them,
//! and no longer than [`MAX_TEXT`] characters.
//!
//! A value can run to megabytes, and the formatter can write many times
//! its octets as text (a Double's exact digits run to hundreds of
//! characters for nine octets). So the octets are cut before they are
//! formatted, not the text after: a value costs at most [`MAX_READ`]
//! octets' worth of formatting, whatever its size. Every value text the
//! ledger keeps is made here, by the planner, a fold and a load alike.
//!
//! A cut text starts with a mark saying what part of the whole it is,
//! `(first 511 of 99982 octets)` or `(first 169 of 302 characters)`, and
//! ends with `…`. The mark comes first so that a view cutting the text
//! again (the TUI's and MCP's confirmations keep 80 characters) keeps it.

use bacnet_encoding::primitives::charset;
use bacnet_encoding::tags::{Tag, TagClass, app_tag, decode_tag, encode_closing_tag, encode_tag};
use bacnet_ops::format::ValueFormat;
use bacnet_ops::target::AddressStyle;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::text::is_hidden;
use bytes::BytesMut;

use super::{Effect, Planned, Preview, Stored, Tier};

/// The longest text kept or shown for a value, in characters, its mark
/// and `…` included. The TUI and MCP's confirmation cut it further, to 80.
pub const MAX_TEXT: usize = 200;

/// The most octets of a value read for its text: room for the first
/// elements of a list or array, and for any one value the formatter shows
/// in [`MAX_TEXT`] characters or fewer.
pub const MAX_READ: usize = 512;

/// What a confirmation says of a change whose old and new values it shows
/// alike though their bytes differ ([`differs_unshown`]).
pub const DIFFERS_UNSHOWN: &str = "the values differ beyond what is shown";

/// Whether `a` and `b` differ in their bytes though a view that shows a
/// value's text as `shown` does shows them alike: each was cut before the
/// difference, or it is a character no screen draws.
pub fn differs_unshown(a: &Stored, b: &Stored, shown: impl Fn(&str) -> String) -> bool {
    a.bytes != b.bytes && alike(&shown(&a.text), &shown(&b.text))
}

/// Whether two texts as shown look the same: equal but for characters that
/// draw nothing, the zero width joiner among them, which a screen keeps.
fn alike(a: &str, b: &str) -> bool {
    let drawn = |ch: &char| !is_hidden(*ch);
    a.chars().filter(drawn).eq(b.chars().filter(drawn))
}

/// The text of the value `item` replaces: `NULL` for an empty slot, `?`
/// for one that couldn't be read.
pub fn replaced(item: &Planned) -> &str {
    match &item.before {
        Some(before) => &before.text,
        None if item.commandable => "NULL",
        None => "?",
    }
}

/// The labels of a write's two values, one line each ([`pair`]).
pub const WRITE: [&str; 2] = ["  now:    ", "  writes: "];

/// The labels of a revert's two values: what its target holds before it,
/// and after.
pub const REVERT: [&str; 2] = ["  before: ", "  after:  "];

/// The labels of the change a write makes to Present_Value.
pub const PRESENT_VALUE: [&str; 2] = ["  Present_Value now:     ", "  Present_Value will be: "];

/// Two values as every confirmation lists them (#3002): a line each, its
/// label first, so that neither shares a line with the other, whatever
/// look-alike or right-to-left characters a device put in it. `shown` is
/// the front end's cleaning and cut of a value that follows a label of so
/// many columns; it returns one line.
pub fn pair(
    labels: [&str; 2],
    values: [&str; 2],
    shown: impl Fn(&str, usize) -> String,
) -> [String; 2] {
    [0, 1].map(|at| format!("{}{}", labels[at], shown(values[at], labels[at].len())))
}

/// Whether [`pair`] shows two values of `item` alike though they differ:
/// the one it replaces and the one it writes, or Present_Value's.
pub fn item_differs_unshown(item: &Planned, shown: impl Fn(&str, usize) -> String) -> bool {
    let value = |text: &str| shown(text, WRITE[0].len());
    let present = |text: &str| shown(text, PRESENT_VALUE[0].len());
    (item.before.as_ref()).is_some_and(|before| differs_unshown(before, &item.value, value))
        || matches!(&item.effect, Effect::Changes { from, to }
            if from != to && alike(&present(from), &present(to)))
}

/// What the confirmation of `preview` at `tier` says, as MCP's
/// confirmation form and the one-shot CLI's preview show it (#2979): what
/// goes out ([`Preview::requests`]), to the device at its address (written
/// as `style` writes it; the confirmation is bound to it, #2560), then each
/// write, in the order sent: its target, its old and new values, what
/// Present_Value does (each value on a line of its own, by [`pair`] with
/// `shown`), and its notes. A change whose old and new values show alike
/// though they differ says so before them, where a view that cuts the
/// text short still shows it.
pub fn confirmation(
    preview: &Preview,
    tier: Tier,
    style: AddressStyle,
    shown: impl Fn(&str, usize) -> String,
) -> String {
    let at = preview.address.styled(style);
    let mut message = format!(
        "Confirm this {tier:?} BACnet write, {}:\n",
        preview.requests(&at)
    );
    for item in &preview.items {
        message.push_str(&format!("- {}\n", item.label()));
        if item_differs_unshown(item, &shown) {
            message.push_str(&format!("  note: {DIFFERS_UNSHOWN}\n"));
        }
        let mut lines = pair(WRITE, [replaced(item), &item.value.text], &shown).to_vec();
        if let Effect::Changes { from, to } = &item.effect {
            lines.extend(pair(PRESENT_VALUE, [from, to], &shown));
        }
        for line in lines {
            message.push_str(&line);
            message.push('\n');
        }
        for note in &item.notes {
            message.push_str(&format!("  note: {note}\n"));
        }
    }
    message.push_str("Values are as the device reports them.");
    message
}

/// `bytes`, a value of `property`, as text by `format`. A value of more
/// than [`MAX_READ`] octets shows as its elements up to the last that ends
/// within them (each context tag still open there closed), and a string
/// running past them as its first characters; the mark says how many of
/// its octets those are, since what the formatter says of the part (a
/// list's count of items, say) is said of the part only. One whose first
/// element runs past them and is no string shows only its size. A text
/// longer than [`MAX_TEXT`] characters is cut to them, its mark counting
/// the characters kept.
pub fn value(format: &ValueFormat<'_>, property: PropertyIdentifier, bytes: &[u8]) -> String {
    match head(bytes) {
        None => marked(format.value(property, bytes), None),
        Some((_, 0)) => format!("({} octets, too long to show)", bytes.len()),
        Some((head, end)) => marked(format.value(property, &head), Some((end, bytes.len()))),
    }
}

/// `bytes` cut after the last element that ends within [`MAX_READ`] octets,
/// or within a string that runs past them ([`start`]), with a closing tag
/// for each context tag still open there, and how many octets of `bytes`
/// that is; `None` when the whole value is within them. Only the tags'
/// headers are read, and only so far.
fn head(bytes: &[u8]) -> Option<(Vec<u8>, usize)> {
    if bytes.len() <= MAX_READ {
        return None;
    }
    let mut open = Vec::new();
    let mut end = 0;
    let mut string = None;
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
            let room = MAX_READ.saturating_sub(content);
            string = start(&tag, &bytes[content..], room).map(|part| (tag.number, content, part));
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
    if let Some((number, content, part)) = string {
        // A part within MAX_READ octets: its length fits.
        encode_tag(&mut head, number, TagClass::Application, part.len() as u32);
        head.extend_from_slice(part);
        end = content + part.len();
    }
    for number in open.into_iter().rev() {
        encode_closing_tag(&mut head, number);
    }
    Some((head.to_vec(), end))
}

/// The start of a string element (`tag`, then its `contents`) that runs
/// past the octets read: its contents within `room` octets, never part of
/// a character. `None` for another element, a character set the formatter
/// doesn't convert, contents that aren't text in their set, or no whole
/// character within `room`.
fn start<'a>(tag: &Tag, contents: &'a [u8], room: usize) -> Option<&'a [u8]> {
    if tag.class != TagClass::Application {
        return None;
    }
    let part = &contents[..room.min(contents.len())];
    let (kept, least) = match tag.number {
        app_tag::OCTET_STRING => (part.len(), 1),
        app_tag::CHARACTER_STRING => {
            let (&set, text) = part.split_first()?;
            let text = match set {
                charset::UTF8 => match core::str::from_utf8(text) {
                    Ok(_) => text.len(),
                    // Cut inside a character: the ones before it.
                    Err(cut) if cut.error_len().is_none() => cut.valid_up_to(),
                    Err(_) => return None,
                },
                charset::UCS2 => text.len() / 2 * 2,
                charset::ISO_8859_1 => text.len(),
                _ => return None,
            };
            // The character set, then at least one character.
            (1 + text, 2)
        }
        _ => return None,
    };
    (kept >= least).then(|| &part[..kept])
}

/// `text` as kept: whole when it was read whole and is within
/// [`MAX_TEXT`] characters; else its first characters, after a mark saying
/// what part they are and before `…`. `read` is the octets read and the
/// value's size, for a value cut before it was formatted; the mark of a
/// text cut only after counts its characters.
fn marked(text: String, read: Option<(usize, usize)>) -> String {
    let total = text.chars().count();
    if read.is_none() && total <= MAX_TEXT {
        return text;
    }
    let mark = |kept: usize| match read {
        Some((end, size)) => format!("(first {end} of {size} octets) "),
        None => format!("(first {kept} of {total} characters) "),
    };
    // The mark is measured with MAX_TEXT for its count: the count kept is
    // less, so its mark is no longer.
    let kept = MAX_TEXT - 1 - mark(MAX_TEXT).chars().count();
    let mut shown = mark(kept);
    shown.extend(text.chars().take(kept));
    shown.push('…');
    shown
}

#[cfg(test)]
mod tests;
