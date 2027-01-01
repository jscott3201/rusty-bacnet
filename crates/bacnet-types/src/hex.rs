//! Octets as hex text, and hex text back to octets: the one codec the stack
//! shares (#2926).
//!
//! [`Hex`] writes octets through [`core::fmt`], so it allocates nothing:
//! two digits per octet, lower or upper case, with or without a separator
//! between octets.
//!
//! The decoders are strict, because several of their callers read text
//! from the network or from an operator: an MCP argument, a signed cursor,
//! a resource URI, a command line, a Python argument, a hub key pin. They
//! take only the digits `0` to `9`, `a` to `f` and `A` to `F`, two to an
//! octet. A sign, white space, a `0x` prefix or any non-ASCII character is
//! refused where it stands; a caller whose documented form allows one of
//! them strips it before decoding. Every input has one outcome, and none
//! panics. The decoders write into the caller's buffer or array, so the
//! number of octets they read is bounded by that buffer and never by the
//! text.
//!
//! With the `alloc` feature, `encode`, `encode_upper`, `decode_vec` and
//! `decode_separated_vec` add owned forms.
//!
//! ```
//! use bacnet_types::hex::{self, Hex, HexError};
//!
//! assert_eq!(Hex::lower(&[0x0a, 0xff]).to_string(), "0aff");
//! assert_eq!(Hex::upper(&[0x0a, 0xff]).separated(':').to_string(), "0A:FF");
//!
//! assert_eq!(hex::decode_array::<2>("0aFF"), Ok([0x0a, 0xff]));
//! let mut buffer = [0; 6];
//! assert_eq!(hex::decode_separated_into("02:00:01", ':', &mut buffer), Ok(&[2, 0, 1][..]));
//!
//! // `u8::from_str_radix` takes a leading `+`; the codec doesn't.
//! assert_eq!(hex::decode_array::<1>("+f"), Err(HexError::InvalidDigit { offset: 0 }));
//! assert_eq!(hex::decode_array::<1>("abc"), Err(HexError::TooLong { capacity: 1 }));
//! assert_eq!(hex::decode_into("", &mut buffer), Err(HexError::Empty));
//! ```

use core::fmt;

/// The digits [`Hex::lower`] writes.
const LOWER: &[u8; 16] = b"0123456789abcdef";
/// The digits [`Hex::upper`] writes.
const UPPER: &[u8; 16] = b"0123456789ABCDEF";

/// Octets written as hex, two digits per octet: `0aff`, or with a
/// separator, `0a:ff`.
///
/// Writing allocates nothing; the digits go out through the formatter a
/// few dozen at a time. The formatter's width, fill and precision are not
/// applied: format into a `String` first to pad one.
///
/// ```
/// use bacnet_types::hex::Hex;
///
/// let octets = [0x02, 0x00, 0x00, 0x00, 0x00, 0x0b];
/// assert_eq!(Hex::lower(&octets).to_string(), "02000000000b");
/// assert_eq!(Hex::lower(&octets).separated(':').to_string(), "02:00:00:00:00:0b");
/// assert_eq!(format!("0x{}", Hex::upper(&octets)), "0x02000000000B");
/// assert_eq!(Hex::lower(&[]).to_string(), "");
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hex<'a> {
    octets: &'a [u8],
    digits: &'static [u8; 16],
    separator: Option<char>,
}

impl<'a> Hex<'a> {
    /// `octets` in lower-case hex, no separator: `0aff`.
    #[must_use]
    pub const fn lower(octets: &'a [u8]) -> Self {
        Self {
            octets,
            digits: LOWER,
            separator: None,
        }
    }

    /// `octets` in upper-case hex, no separator: `0AFF`.
    #[must_use]
    pub const fn upper(octets: &'a [u8]) -> Self {
        Self {
            octets,
            digits: UPPER,
            separator: None,
        }
    }

    /// The same digits with `separator` between each two octets: with
    /// `':'`, `0a:ff`.
    #[must_use]
    pub const fn separated(self, separator: char) -> Self {
        Self {
            separator: Some(separator),
            ..self
        }
    }
}

impl fmt::Display for Hex<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Room for a separator of up to four bytes and two digits past
        // the flush point.
        let mut buffer = [0u8; 64];
        let mut encoded = [0u8; 4];
        let separator: &[u8] = match self.separator {
            Some(separator) => separator.encode_utf8(&mut encoded).as_bytes(),
            None => &[],
        };
        let mut len = 0;
        for (index, octet) in self.octets.iter().enumerate() {
            if len + separator.len() + 2 > buffer.len() {
                flush(f, &buffer[..len])?;
                len = 0;
            }
            if index > 0 {
                // A byte at a time, not `copy_from_slice`: a size-optimized
                // build shares generic instances, and an instance of
                // `copy_from_slice_impl` here becomes the one every
                // dependent's firmware image calls, which changes what
                // inlines there (#2926: up to 208 bytes on the device image).
                for &byte in separator {
                    buffer[len] = byte;
                    len += 1;
                }
            }
            buffer[len] = self.digits[usize::from(octet >> 4)];
            buffer[len + 1] = self.digits[usize::from(octet & 0x0f)];
            len += 2;
        }
        flush(f, &buffer[..len])
    }
}

/// Write `text`, which holds only ASCII digits and whole UTF-8 separators.
fn flush(f: &mut fmt::Formatter<'_>, text: &[u8]) -> fmt::Result {
    f.write_str(core::str::from_utf8(text).map_err(|_| fmt::Error)?)
}

/// Why hex text didn't decode. Each kind of bad input has one variant; an
/// offset counts bytes of the text from 0, so it may fall inside a
/// multi-byte character.
///
/// The checks run in this order, and the first that fails is the error:
/// empty text ([`Empty`](Self::Empty)); more text than the destination can
/// hold ([`TooLong`](Self::TooLong), from the length alone, before any
/// digit is read); then from the start, a byte that isn't a hex digit
/// ([`InvalidDigit`](Self::InvalidDigit)) or a missing or extra separator
/// ([`Separator`](Self::Separator)); a last octet with one digit
/// ([`OddLength`](Self::OddLength)); and for a fixed-size array, fewer
/// octets than it holds ([`TooShort`](Self::TooShort)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum HexError {
    /// No text at all. Callers whose form allows no octets check for empty
    /// text before decoding.
    #[error("no hex digits")]
    Empty,
    /// More text than `capacity` octets take.
    #[error("more than {capacity} octets of hex")]
    TooLong {
        /// The most octets the destination holds.
        capacity: usize,
    },
    /// A byte that isn't a hex digit, at this offset: a sign, white space,
    /// a `0x` prefix, another letter or part of a non-ASCII character.
    #[error("not a hex digit at offset {offset}")]
    InvalidDigit {
        /// The byte's offset in the text.
        offset: usize,
    },
    /// In separated text, something other than the separator between two
    /// octets, or a separator after the last one, at this offset.
    #[error("a missing or misplaced separator at offset {offset}")]
    Separator {
        /// The byte's offset in the text.
        offset: usize,
    },
    /// A last octet with only one digit.
    #[error("an odd number of hex digits")]
    OddLength,
    /// Fewer octets than a fixed-size destination holds.
    #[error("{found} octets of hex where {expected} are needed")]
    TooShort {
        /// The octets the destination holds.
        expected: usize,
        /// The octets the text holds.
        found: usize,
    },
}

/// The value of one hex digit, either case; `None` for any other byte.
const fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The octet the two digits at `offset` spell.
fn octet(high: u8, low: u8, offset: usize) -> Result<u8, HexError> {
    let high = digit(high).ok_or(HexError::InvalidDigit { offset })?;
    let low = digit(low).ok_or(HexError::InvalidDigit { offset: offset + 1 })?;
    Ok(high << 4 | low)
}

/// Decode hex digits with nothing between the octets (`0aff`) into `out`,
/// and give the octets written: one for every two digits, either case.
///
/// Text longer than `out` holds is refused from its length alone, so the
/// work is bounded by `out` whatever the text. On an error, `out`'s
/// contents are unspecified.
///
/// ```
/// use bacnet_types::hex::{self, HexError};
///
/// let mut buffer = [0; 4];
/// assert_eq!(hex::decode_into("0AfF", &mut buffer), Ok(&[0x0a, 0xff][..]));
/// assert_eq!(hex::decode_into("0a fF", &mut buffer), Err(HexError::InvalidDigit { offset: 2 }));
/// assert_eq!(hex::decode_into("0a0", &mut buffer), Err(HexError::OddLength));
/// assert_eq!(hex::decode_into("00".repeat(5), &mut buffer), Err(HexError::TooLong { capacity: 4 }));
/// ```
///
/// # Errors
///
/// [`HexError::Empty`], [`HexError::TooLong`], [`HexError::InvalidDigit`]
/// or [`HexError::OddLength`], in that order of checking.
pub fn decode_into(text: impl AsRef<[u8]>, out: &mut [u8]) -> Result<&[u8], HexError> {
    let written = decode_compact(text.as_ref(), out)?;
    Ok(&out[..written])
}

fn decode_compact(text: &[u8], out: &mut [u8]) -> Result<usize, HexError> {
    if text.is_empty() {
        return Err(HexError::Empty);
    }
    if text.len() > out.len().saturating_mul(2) {
        return Err(HexError::TooLong {
            capacity: out.len(),
        });
    }
    let (pairs, rest) = text.as_chunks::<2>();
    for (index, ([high, low], slot)) in pairs.iter().zip(out.iter_mut()).enumerate() {
        *slot = octet(*high, *low, 2 * index)?;
    }
    if let [last] = rest {
        digit(*last).ok_or(HexError::InvalidDigit {
            offset: text.len() - 1,
        })?;
        return Err(HexError::OddLength);
    }
    Ok(pairs.len())
}

/// Decode exactly `N` octets of hex digits with nothing between them, as
/// [`decode_into`] reads them.
///
/// ```
/// use bacnet_types::hex::{self, HexError};
///
/// assert_eq!(hex::decode_array::<3>("0004d2"), Ok([0x00, 0x04, 0xd2]));
/// assert_eq!(
///     hex::decode_array::<3>("04d2"),
///     Err(HexError::TooShort { expected: 3, found: 2 }),
/// );
/// ```
///
/// # Errors
///
/// [`decode_into`]'s, then [`HexError::TooShort`] for fewer than `N`
/// octets.
pub fn decode_array<const N: usize>(text: impl AsRef<[u8]>) -> Result<[u8; N], HexError> {
    let mut out = [0u8; N];
    let found = decode_compact(text.as_ref(), &mut out)?;
    exact(out, found)
}

fn exact<const N: usize>(out: [u8; N], found: usize) -> Result<[u8; N], HexError> {
    if found < N {
        return Err(HexError::TooShort { expected: N, found });
    }
    Ok(out)
}

/// Decode octets written as two hex digits each with `separator` between
/// each two of them (`02:00:01` with `':'`) into `out`, and give the
/// octets written.
///
/// Every octet has exactly two digits, and exactly one separator stands
/// between each two octets: none before the first or after the last. Text
/// longer than `out` holds is refused from its length alone. On an error,
/// `out`'s contents are unspecified.
///
/// ```
/// use bacnet_types::hex::{self, HexError};
///
/// let mut buffer = [0; 6];
/// assert_eq!(hex::decode_separated_into("0a-FF", '-', &mut buffer), Ok(&[0x0a, 0xff][..]));
/// assert_eq!(
///     hex::decode_separated_into("0a:ff:", ':', &mut buffer),
///     Err(HexError::Separator { offset: 5 }),
/// );
/// assert_eq!(
///     hex::decode_separated_into("0a:f", ':', &mut buffer),
///     Err(HexError::OddLength),
/// );
/// ```
///
/// # Errors
///
/// [`HexError::Empty`], [`HexError::TooLong`], [`HexError::InvalidDigit`],
/// [`HexError::Separator`] or [`HexError::OddLength`].
pub fn decode_separated_into(
    text: impl AsRef<[u8]>,
    separator: char,
    out: &mut [u8],
) -> Result<&[u8], HexError> {
    let written = decode_separated(text.as_ref(), separator, out)?;
    Ok(&out[..written])
}

fn decode_separated(text: &[u8], separator: char, out: &mut [u8]) -> Result<usize, HexError> {
    let mut encoded = [0u8; 4];
    let separator = separator.encode_utf8(&mut encoded).as_bytes();
    if text.is_empty() {
        return Err(HexError::Empty);
    }
    // `n` octets take `n * (2 + separator) - separator` bytes.
    let longest = out
        .len()
        .saturating_mul(2 + separator.len())
        .saturating_sub(separator.len());
    if text.len() > longest {
        return Err(HexError::TooLong {
            capacity: out.len(),
        });
    }
    let capacity = out.len();
    let mut rest = text;
    let mut written = 0;
    loop {
        let offset = text.len() - rest.len();
        match rest {
            // Only after a separator: the text isn't empty.
            [] => {
                return Err(HexError::Separator {
                    offset: offset.saturating_sub(separator.len()),
                });
            }
            [last] => {
                digit(*last).ok_or(HexError::InvalidDigit { offset })?;
                return Err(HexError::OddLength);
            }
            [high, low, tail @ ..] => {
                // The length check above keeps `written` in `out`.
                let slot = out.get_mut(written).ok_or(HexError::TooLong { capacity })?;
                *slot = octet(*high, *low, offset)?;
                written += 1;
                rest = tail;
            }
        }
        if rest.is_empty() {
            return Ok(written);
        }
        rest = strip(rest, separator).ok_or(HexError::Separator { offset: offset + 2 })?;
    }
}

/// `text` without `prefix` at its start, compared a byte at a time.
///
/// Not `<[u8]>::strip_prefix`: like `copy_from_slice` in [`Hex`]'s
/// `Display`, its generic instance here would become the one every
/// dependent links, which moves inlining in the firmware images (#2926:
/// 228 bytes on the device image).
fn strip<'t>(text: &'t [u8], prefix: &[u8]) -> Option<&'t [u8]> {
    let mut rest = text;
    for &want in prefix {
        let (&got, tail) = rest.split_first()?;
        if got != want {
            return None;
        }
        rest = tail;
    }
    Some(rest)
}

/// Decode exactly `N` octets of separated hex, as
/// [`decode_separated_into`] reads them.
///
/// ```
/// use bacnet_types::hex;
///
/// assert_eq!(
///     hex::decode_separated_array::<6>("02:00:00:00:00:0B", ':'),
///     Ok([0x02, 0, 0, 0, 0, 0x0b]),
/// );
/// // `u8::from_str_radix` would take this pair as 0x0F.
/// assert!(hex::decode_separated_array::<6>("+f:00:00:00:00:00", ':').is_err());
/// ```
///
/// # Errors
///
/// [`decode_separated_into`]'s, then [`HexError::TooShort`] for fewer
/// than `N` octets.
pub fn decode_separated_array<const N: usize>(
    text: impl AsRef<[u8]>,
    separator: char,
) -> Result<[u8; N], HexError> {
    let mut out = [0u8; N];
    let found = decode_separated(text.as_ref(), separator, &mut out)?;
    exact(out, found)
}

/// `octets` in lower-case hex with no separator, as an owned string:
/// [`Hex::lower`] written out.
///
/// ```
/// assert_eq!(bacnet_types::hex::encode(&[0x0a, 0xff]), "0aff");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode(octets: &[u8]) -> alloc::string::String {
    owned(octets, LOWER)
}

/// `octets` in upper-case hex with no separator, as an owned string:
/// [`Hex::upper`] written out.
///
/// ```
/// assert_eq!(bacnet_types::hex::encode_upper(&[0x0a, 0xff]), "0AFF");
/// ```
#[cfg(feature = "alloc")]
#[must_use]
pub fn encode_upper(octets: &[u8]) -> alloc::string::String {
    owned(octets, UPPER)
}

/// `octets` spelled with `digits`, two to an octet, in a string of exactly
/// that length.
///
/// Not `write!` into a `String`: like `copy_from_slice` in [`Hex`]'s
/// `Display`, the `Vec<u8>::reserve` instance that brings here would
/// become the one every dependent links, which moves inlining in the
/// firmware images that use `alloc` (#2926: up to 172 bytes).
#[cfg(feature = "alloc")]
fn owned(octets: &[u8], digits: &[u8; 16]) -> alloc::string::String {
    let mut text = alloc::vec![0u8; octets.len().saturating_mul(2)];
    for (pair, octet) in text.as_chunks_mut::<2>().0.iter_mut().zip(octets) {
        *pair = [
            digits[usize::from(octet >> 4)],
            digits[usize::from(octet & 0x0f)],
        ];
    }
    // Every byte is an ASCII digit, so this never falls back.
    alloc::string::String::from_utf8(text).unwrap_or_default()
}

/// Decode hex digits with nothing between the octets into a new vector,
/// as [`decode_into`] reads them.
///
/// The vector holds at most half as many octets as the text has bytes, so
/// it never grows past the text the caller already holds; a length is
/// never taken from the text's content.
///
/// ```
/// use bacnet_types::hex::{self, HexError};
///
/// assert_eq!(hex::decode_vec("0aFF"), Ok(vec![0x0a, 0xff]));
/// assert_eq!(hex::decode_vec("0x0a"), Err(HexError::InvalidDigit { offset: 1 }));
/// ```
///
/// # Errors
///
/// [`HexError::Empty`], [`HexError::InvalidDigit`] or
/// [`HexError::OddLength`]; never [`HexError::TooLong`].
#[cfg(feature = "alloc")]
pub fn decode_vec(text: impl AsRef<[u8]>) -> Result<alloc::vec::Vec<u8>, HexError> {
    let text = text.as_ref();
    let mut out = alloc::vec![0u8; text.len().div_ceil(2)];
    let written = decode_compact(text, &mut out)?;
    out.truncate(written);
    Ok(out)
}

/// Decode separated hex into a new vector, as [`decode_separated_into`]
/// reads it.
///
/// Like [`decode_vec`], the vector never grows past half the text the
/// caller already holds.
///
/// ```
/// use bacnet_types::hex::{self, HexError};
///
/// assert_eq!(hex::decode_separated_vec("02:00:01", ':'), Ok(vec![2, 0, 1]));
/// assert_eq!(hex::decode_separated_vec("02:00:", ':'), Err(HexError::Separator { offset: 5 }));
/// ```
///
/// # Errors
///
/// [`HexError::Empty`], [`HexError::InvalidDigit`], [`HexError::Separator`]
/// or [`HexError::OddLength`]; never [`HexError::TooLong`].
#[cfg(feature = "alloc")]
pub fn decode_separated_vec(
    text: impl AsRef<[u8]>,
    separator: char,
) -> Result<alloc::vec::Vec<u8>, HexError> {
    let text = text.as_ref();
    // More room than the octets need, never less: each takes two digits.
    let mut out = alloc::vec![0u8; text.len().div_ceil(2)];
    let written = decode_separated(text, separator, &mut out)?;
    out.truncate(written);
    Ok(out)
}

#[cfg(test)]
#[path = "hex_tests.rs"]
mod tests;
