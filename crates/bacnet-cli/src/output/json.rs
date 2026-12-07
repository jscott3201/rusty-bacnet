//! The CLI's one JSON writer (#3003): every JSON document the `bacnet`
//! command prints, pretty or compact, goes through [`write()`].
//!
//! JSON output keeps a device's exact text: an object name, a decoded
//! string, an event's message. serde_json escapes only `"`, `\` and the
//! controls below U+0020, so DEL, a C1 control (U+009B opens an escape
//! sequence on some terminals) or a bidirectional override would reach an
//! interactive terminal as it is. This writer also writes each character
//! [`is_unsafe_on_screen`] matches as a `\uXXXX` escape (a UTF-16
//! surrogate pair above U+FFFF): the set the table output and the TUI
//! clean, so the three agree. A JSON reader reads the same string back;
//! only the bytes on stdout change. The controls below U+0020 keep
//! serde_json's own escapes (`\n`, `\u001b`).

use std::io;

use bacnet_ops::format::is_unsafe_on_screen;
use serde::Serialize;
use serde_json::ser::{CharEscape, CompactFormatter, Formatter, PrettyFormatter, Serializer};

/// How [`write()`] lays a document out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// Indented two spaces a level, a member a line: a one-shot command's
    /// result.
    Pretty,
    /// One line with no spaces: a line of a JSON Lines stream, a refusal,
    /// a report a script reads.
    Compact,
}

/// Write `value` to `out` as JSON laid out as `layout`, with the
/// characters [`is_unsafe_on_screen`] matches escaped in every string,
/// object keys included.
///
/// # Errors
///
/// A failed write to `out`, or a value serde_json can't serialize (a map
/// with keys that aren't strings).
pub(crate) fn write<W, T>(out: W, value: &T, layout: Layout) -> serde_json::Result<()>
where
    W: io::Write,
    T: Serialize + ?Sized,
{
    match layout {
        Layout::Pretty => value.serialize(&mut Serializer::with_formatter(
            out,
            Escaping(PrettyFormatter::new()),
        )),
        Layout::Compact => value.serialize(&mut Serializer::with_formatter(
            out,
            Escaping(CompactFormatter),
        )),
    }
}

/// `value` as pretty JSON text ([`write()`] with [`Layout::Pretty`]).
///
/// # Errors
///
/// A value serde_json can't serialize.
pub(crate) fn pretty<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    text(value, Layout::Pretty)
}

/// `value` as one line of compact JSON ([`write()`] with
/// [`Layout::Compact`]).
///
/// # Errors
///
/// A value serde_json can't serialize.
pub(crate) fn compact<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    text(value, Layout::Compact)
}

fn text<T: Serialize + ?Sized>(value: &T, layout: Layout) -> serde_json::Result<String> {
    let mut out = Vec::with_capacity(128);
    write(&mut out, value, layout)?;
    // serde_json writes UTF-8 and the escapes are ASCII, so this holds.
    String::from_utf8(out)
        .map_err(|error| serde_json::Error::io(io::Error::new(io::ErrorKind::InvalidData, error)))
}

/// A formatter that lays out as `F` does and escapes the characters
/// [`is_unsafe_on_screen`] matches in each string fragment; every other
/// call goes to `F` unchanged.
struct Escaping<F>(F);

/// Forward each named [`Formatter`] call to the wrapped formatter.
macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {$(
        #[inline]
        fn $name<W: ?Sized + io::Write>(&mut self, writer: &mut W $(, $arg: $ty)*) -> io::Result<()> {
            self.0.$name(writer $(, $arg)*)
        }
    )*};
}

impl<F: Formatter> Formatter for Escaping<F> {
    /// `fragment` is string text serde_json leaves as it is: no `"`, `\`
    /// or control below U+0020, which it escapes itself. Each unsafe
    /// character in it goes out as its escape; each run between them goes
    /// to `F`.
    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        let mut start = 0;
        for (at, ch) in fragment.char_indices() {
            if !is_unsafe_on_screen(ch) {
                continue;
            }
            if start < at {
                self.0.write_string_fragment(writer, &fragment[start..at])?;
            }
            let mut units = [0; 2];
            for unit in ch.encode_utf16(&mut units) {
                write!(writer, "\\u{unit:04x}")?;
            }
            start = at + ch.len_utf8();
        }
        if start < fragment.len() {
            self.0.write_string_fragment(writer, &fragment[start..])?;
        }
        Ok(())
    }

    forward! {
        write_null();
        write_bool(value: bool);
        write_i8(value: i8);
        write_i16(value: i16);
        write_i32(value: i32);
        write_i64(value: i64);
        write_i128(value: i128);
        write_u8(value: u8);
        write_u16(value: u16);
        write_u32(value: u32);
        write_u64(value: u64);
        write_u128(value: u128);
        write_f32(value: f32);
        write_f64(value: f64);
        write_number_str(value: &str);
        begin_string();
        end_string();
        write_char_escape(char_escape: CharEscape);
        write_byte_array(value: &[u8]);
        begin_array();
        end_array();
        begin_array_value(first: bool);
        end_array_value();
        begin_object();
        end_object();
        begin_object_key(first: bool);
        end_object_key();
        begin_object_value();
        end_object_value();
        write_raw_fragment(fragment: &str);
    }
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
