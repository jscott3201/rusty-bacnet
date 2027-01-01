//! JSON that is safe to print to a terminal (#3003): serde_json's own
//! output with every character [`is_unsafe_on_screen`] matches written as
//! a `\uXXXX` escape.
//!
//! JSON output keeps a device's exact text: an object name, a decoded
//! string, an event's message. serde_json escapes only `"`, `\` and the
//! controls below U+0020, so DEL, a C1 control (U+009B opens an escape
//! sequence on some terminals) or a bidirectional override would reach an
//! interactive terminal as it is. [`write()`] also escapes each character
//! [`is_unsafe_on_screen`] matches, a UTF-16 surrogate pair above U+FFFF:
//! the set the CLI's tables and the TUI clean, so they agree. A JSON reader
//! reads the same strings back; only the bytes change. The `bacnet` CLI
//! prints all of its JSON through it (`bacnet mcp`'s JSON-RPC, which an
//! agent host reads, goes through rmcp instead), and `bacnet_ops`'
//! inventory writes its JSON with it.
//!
//! ```
//! use bacnet_ops_core::format::json;
//!
//! let name = "Zone\u{202e}A\u{9b}2J\u{7f}";
//! let text = json::compact(&name).unwrap();
//! assert_eq!(text, r#""Zone\u202eA\u009b2J\u007f""#);
//! assert_eq!(serde_json::from_str::<String>(&text).unwrap(), name);
//! ```

use std::io;

use serde::Serialize;
use serde_json::ser::{CharEscape, CompactFormatter, Formatter, PrettyFormatter, Serializer};

use super::is_unsafe_on_screen;

/// How [`write()`] lays a document out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// serde_json's pretty layout: indented two spaces a level, a member a
    /// line.
    Pretty,
    /// serde_json's compact layout: one line with no spaces, as a line of
    /// a JSON Lines stream needs.
    Compact,
}

/// Write `value` to `out` as JSON laid out as `layout`, with the
/// characters [`is_unsafe_on_screen`] matches escaped in every string,
/// object keys included.
///
/// # Errors
///
/// A failed write to `out`, or a value serde_json can't serialize (a map
/// whose keys aren't strings).
pub fn write<W, T>(out: W, value: &T, layout: Layout) -> serde_json::Result<()>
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
pub fn pretty<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
    text(value, Layout::Pretty)
}

/// `value` as one line of compact JSON ([`write()`] with
/// [`Layout::Compact`]).
///
/// # Errors
///
/// A value serde_json can't serialize.
pub fn compact<T: Serialize + ?Sized>(value: &T) -> serde_json::Result<String> {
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
/// [`is_unsafe_on_screen`] matches in string and raw fragments; every other
/// call goes to `F` unchanged.
struct Escaping<F>(F);

impl<F> Escaping<F> {
    /// Write `fragment`, each character [`escaped`] matches as its escape
    /// and each run between them through `forward`.
    fn escape<W: ?Sized + io::Write>(
        writer: &mut W,
        fragment: &str,
        mut forward: impl FnMut(&mut W, &str) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut start = 0;
        for (at, ch) in fragment.char_indices() {
            if !escaped(ch) {
                continue;
            }
            if start < at {
                forward(writer, &fragment[start..at])?;
            }
            let mut units = [0; 2];
            for unit in ch.encode_utf16(&mut units) {
                write!(writer, "\\u{unit:04x}")?;
            }
            start = at + ch.len_utf8();
        }
        if start < fragment.len() {
            forward(writer, &fragment[start..])?;
        }
        Ok(())
    }
}

/// Whether the writer escapes `ch`: a character [`is_unsafe_on_screen`]
/// matches, but JSON's whitespace (tab, line feed, carriage return), which
/// in a raw fragment stands between tokens, where an escape would be
/// invalid. A string fragment never holds those three (serde_json escapes
/// them itself). Valid JSON holds every other unsafe character only inside
/// a string, so its escape is valid wherever it stands; and a raw fragment
/// built outside serde_json's contract still can't pass another control
/// (ESC included) to the terminal.
fn escaped(ch: char) -> bool {
    !matches!(ch, '\t' | '\n' | '\r') && is_unsafe_on_screen(ch)
}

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
    /// or control below U+0020, which it escapes itself.
    fn write_string_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        Self::escape(writer, fragment, |writer, run| {
            self.0.write_string_fragment(writer, run)
        })
    }

    /// `fragment` is JSON text already made (a `serde_json::value::RawValue`
    /// with serde_json's `raw_value` feature, which another crate in a
    /// build may turn on): its unsafe characters can only stand inside its
    /// strings, so they are escaped as a string's are.
    fn write_raw_fragment<W: ?Sized + io::Write>(
        &mut self,
        writer: &mut W,
        fragment: &str,
    ) -> io::Result<()> {
        Self::escape(writer, fragment, |writer, run| {
            self.0.write_raw_fragment(writer, run)
        })
    }

    // The rest of serde_json's `Formatter`, checked against serde_json
    // 1.0.154 (31 methods, the two above included). A method missing here
    // falls back to the trait's default and loses `F`'s layout.
    // `layouts_match_serde_json_when_nothing_is_unsafe` catches that only
    // for today's methods the pretty formatter overrides: a method a later
    // serde_json adds needs adding here by hand. Escaping doesn't depend
    // on this list; every string still reaches `write_string_fragment`.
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
    }
}

#[cfg(test)]
#[path = "json_tests.rs"]
mod tests;
