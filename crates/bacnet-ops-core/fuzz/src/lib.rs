//! What the `ops_decode` target checks. An input's first octet picks the
//! link, by its value modulo 4 ([`LINKS`]: B/IP, B/IPv6, BACnet/SC,
//! MS/TP). The rest is a frame of that link, as a capture or a pasted hex
//! dump hands it to `bacnet_ops_core::decode`, and the same octets are
//! read on their own as an NPDU and as an APDU too.
//!
//! With all three [`REPEAT`] bits of the first octet set, one input in
//! eight, the rest stands for longer octets instead ([`expand`]): a prefix,
//! a chunk repeated a given number of times, and what follows. libFuzzer's
//! length bound keeps raw inputs to one B/IP datagram, too short to hold
//! the 10,000 elements past which the tag walk stops; a frame up to 65,535
//! octets, or a pasted NPDU or APDU of any length, holds more, and a repeat
//! reaches them. A long input costs every check that reads it, so a repeat
//! stands for at most [`MAX_EXPANDED`] octets: room for the 10,001st
//! element when the elements are one octet each, which is all the bound
//! needs. For any octets:
//!
//! - Nothing panics: [`summarize_frame`], [`decode_tree`] and [`link`] of
//!   the frame, and [`summarize_npdu`], [`decode_npdu_tree`] and
//!   [`decode_apdu_tree`] of the octets alone. The trees reach the named
//!   decoders of the common services and the tag walk of every other
//!   service's parameters.
//! - Every field of each tree spans octets of its input: its start is no
//!   later than its end, and its range lies inside its parent field's, or
//!   for a top-level field inside the input.
//! - The NPDU [`link`] finds lies inside the frame (`bacnet-ops` and the
//!   TUI slice the captured octets with its range), and so do the encoded
//!   octets an extended MS/TP frame's NPDU was decoded from.
//! - The summary's `parse_error` is set exactly when the link reports the
//!   frame malformed, or the link finds an NPDU and [`decode_npdu_layer`]
//!   refuses it; [`summarize_npdu`]'s exactly when [`decode_npdu_layer`]
//!   refuses the octets.
//! - The summary and the tree name the same link message: the tree's first
//!   field is the link header, labelled with the summary's `link_message`.
//!
//! libFuzzer stands in for the rest of what a decoder of untrusted input
//! owes: no overflow (the target builds with debug assertions), no
//! allocation past its limit and no stack overflow.
//!
//! The seed inputs in `seeds/ops_decode/` are built by the `seeds` module;
//! `cargo test`, which `fuzz.sh check` runs, replays every one through
//! [`check`].

use std::borrow::Cow;
use std::ops::Range;

use bacnet_ops_core::decode::decode_npdu_layer;
use bacnet_ops_core::decode::frame::{Framing, Npdu, link, summarize_frame, summarize_npdu};
use bacnet_ops_core::decode::tree::{Field, decode_apdu_tree, decode_npdu_tree, decode_tree};
use bytes::Bytes;

#[cfg(test)]
mod seeds;

/// The links an input's first octet picks from, by its value modulo 4, each
/// with the name its header field in the tree starts with.
pub const LINKS: [(Framing, &str); 4] = [
    (Framing::Bip, "BVLL"),
    (Framing::Bip6, "BVLL6"),
    (Framing::Sc, "BVLC-SC"),
    (Framing::Mstp, "MS/TP"),
];

/// The bits of an input's first octet that, all set, make the rest a
/// repeat: one input in eight. A repeat's checks read many times the
/// octets a plain input's do, so a rare repeat leaves the fuzzer most of
/// its time for the rest.
pub const REPEAT: u8 = 0x1C;
/// The most times a repeat repeats its chunk: past the tag walk's bound of
/// 10,000 elements, with some to spare.
pub const MAX_REPEATS: usize = 10_500;
/// The most octets a repeat stands for: [`MAX_REPEATS`] one-octet chunks
/// beside as long a prefix and tail as the target's longest input
/// (`flags/ops_decode`) holds. The B/IP seed of 10,000 Nulls, about 10,030
/// octets, fits too.
pub const MAX_EXPANDED: usize = 16_384;

/// The link `input`'s first octet picks, the name its tree header starts
/// with, and the octets the rest stands for; `None` for an empty input.
pub fn split(input: &[u8]) -> Option<(Framing, &'static str, Cow<'_, [u8]>)> {
    let (&selector, rest) = input.split_first()?;
    let (framing, header) = LINKS[usize::from(selector % 4)];
    let repeat = (selector & REPEAT == REPEAT)
        .then(|| expand(rest))
        .flatten();
    let octets = match repeat {
        Some(expanded) => Cow::Owned(expanded),
        None => Cow::Borrowed(rest),
    };
    Some((framing, header, octets))
}

/// `rest` read as a repeat: a count (two octets, most significant first), a
/// prefix (its length in one octet, then its octets), a chunk (the same),
/// and what follows. Stands for the prefix, the chunk that many times, and
/// what follows, with the count cut to [`MAX_REPEATS`] and to what fits in
/// [`MAX_EXPANDED`] octets. `None` when `rest` is too short to hold one.
pub fn expand(rest: &[u8]) -> Option<Vec<u8>> {
    let (&[high, low, prefix_length], rest) = rest.split_first_chunk()?;
    let (prefix, rest) = rest.split_at_checked(usize::from(prefix_length))?;
    let (&chunk_length, rest) = rest.split_first()?;
    let (chunk, rest) = rest.split_at_checked(usize::from(chunk_length))?;
    let room = MAX_EXPANDED.saturating_sub(prefix.len() + rest.len());
    let count = usize::from(u16::from_be_bytes([high, low]))
        .min(MAX_REPEATS)
        .min(room.checked_div(chunk.len()).unwrap_or(0));
    let mut expanded = Vec::with_capacity(prefix.len() + chunk.len() * count + rest.len());
    expanded.extend_from_slice(prefix);
    for _ in 0..count {
        expanded.extend_from_slice(chunk);
    }
    expanded.extend_from_slice(rest);
    Some(expanded)
}

/// Runs every check on `input`.
pub fn check(input: &[u8]) {
    let Some((framing, header, octets)) = split(input) else {
        return;
    };
    check_frame(framing, header, &octets);
    check_bare(&octets);
}

/// The checks on `frame` read as a frame of `framing`, whose tree header is
/// named `header`.
fn check_frame(framing: Framing, header: &str, frame: &[u8]) {
    let whole = 0..frame.len();
    let found = link(framing, frame);
    let npdu = match &found.npdu {
        Some(Npdu::At(range)) => {
            within(range, &whole, "the link's NPDU");
            Some(Bytes::copy_from_slice(&frame[range.clone()]))
        }
        Some(Npdu::Encoded { wire, data }) => {
            within(wire, &whole, "an extended frame's encoded NPDU");
            Some(Bytes::copy_from_slice(data))
        }
        None => None,
    };

    let summary = summarize_frame(framing, frame);
    assert_eq!(summary.link_message, found.name, "the link message");
    let refused = npdu.is_some_and(|npdu| decode_npdu_layer(npdu).is_err());
    assert_eq!(
        summary.parse_error.is_some(),
        found.malformed || refused,
        "parse_error with the link {} and the NPDU layer {}: {summary:?}",
        if found.malformed { "malformed" } else { "read" },
        if refused { "refused" } else { "read or absent" },
    );

    let tree = decode_tree(framing, frame);
    let first = tree.first().expect("the tree starts with the link header");
    assert_eq!(
        first.label,
        format!("{header}: {}", summary.link_message),
        "the link header names the summary's link message"
    );
    fields_within(&tree, &whole);
}

/// The checks on `octets` read on their own, as an NPDU and as an APDU.
fn check_bare(octets: &[u8]) {
    let summary = summarize_npdu(octets);
    let refused = decode_npdu_layer(Bytes::copy_from_slice(octets)).is_err();
    assert_eq!(
        summary.parse_error.is_some(),
        refused,
        "a bare NPDU's parse_error: {summary:?}"
    );
    let whole = 0..octets.len();
    fields_within(&decode_npdu_tree(octets), &whole);
    fields_within(&[decode_apdu_tree(octets)], &whole);
}

/// Each of `fields` and their parts lies inside `parent`, the range of the
/// field they are parts of.
fn fields_within(fields: &[Field], parent: &Range<usize>) {
    for field in fields {
        within(&field.range, parent, &field.label);
        fields_within(&field.children, &field.range);
    }
}

/// `range` runs forwards inside `outer`.
fn within(range: &Range<usize>, outer: &Range<usize>, what: &str) {
    assert!(
        range.start <= range.end && outer.start <= range.start && range.end <= outer.end,
        "{what}: {range:?} isn't inside {outer:?}"
    );
}
