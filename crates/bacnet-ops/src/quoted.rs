//! A character string in double quotes, as the value formatter shows one
//! and the value grammar reads one back (#2993).
//!
//! Inside the quotes a `"` is written `\"`, a `\` is written `\\`, and a
//! character that would change how a line reads without showing itself is
//! written `\u{..}`, its code in hex: a control character (a newline, a
//! tab, an escape), a line or paragraph separator, and an invisible format
//! character such as a bidirectional override, the set
//! [`bacnet_types::text`] names. So a string from a device can't imitate
//! the end of its own quotes and the start of another value (`x" -> "safe`
//! shows as `"x\" -> \"safe"`), can't move a terminal's cursor or reorder
//! what follows it, and a shown value typed back writes the string it
//! shows. The zero width joiner stays as it is, as every screen keeps it
//! ([`is_hidden_on_screen`]).
//!
//! [`unquote`] reads those three escapes and refuses any other backslash
//! sequence, so a form not defined here can't be given a meaning later
//! that changes what an old line writes.
//!
//! One string has many spellings that [`unquote`] reads alike: `"A"`,
//! `"\u{41}"` and `"\u{0041}"` are the same string. [`quote`] writes only
//! one of them, so a shown value is always text made from the value's
//! bytes, never text someone typed; that is why the write and revert
//! approvals show values the formatter made from the bytes to be sent.

use core::fmt::Write as _;

use bacnet_types::text::{breaks_line, is_hidden_on_screen};

/// `text` in double quotes, escaped as the module says.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ch if escaped(ch) => {
                // Writing to a String can't fail.
                let _ = write!(out, "\\u{{{:x}}}", u32::from(ch));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Whether [`quote`] writes `ch` as `\u{..}`: a control character, a line
/// or paragraph separator, or a character a screen drops.
fn escaped(ch: char) -> bool {
    breaks_line(ch) || is_hidden_on_screen(ch)
}

/// The string quoted at the start of `text`, its escapes read, and the
/// byte offset just past its closing quote; what follows is the caller's.
/// Any spelling of a string reads back: a character as itself or by its
/// code, with leading zeros or without; [`quote`] writes one spelling.
///
/// # Errors
///
/// Text that doesn't open with a double quote; a backslash followed by
/// anything but `"`, `\` or `u{..}` (one to six hex digits naming a
/// character); and a string with no closing quote. Each error names the
/// character it found, counting from 1 at the opening quote.
pub fn unquote(text: &str) -> Result<(String, usize), String> {
    let mut chars = text.char_indices();
    if chars.next().map(|(_, ch)| ch) != Some('"') {
        return Err("a string opens with a double quote".into());
    }
    let mut out = String::new();
    // Characters read so far, the opening quote included.
    let mut count = 1;
    while let Some((at, ch)) = chars.next() {
        count += 1;
        match ch {
            '"' => return Ok((out, at + 1)),
            '\\' => {
                let escape = count;
                let Some((next_at, next)) = chars.next() else {
                    break;
                };
                count += 1;
                match next {
                    '"' | '\\' => out.push(next),
                    'u' => {
                        let rest = &text[next_at + 1..];
                        let (ch, used) = code(rest).ok_or_else(|| bad_code(escape))?;
                        out.push(ch);
                        // The braces and digits, all ASCII.
                        for _ in 0..used {
                            chars.next();
                        }
                        count += used;
                    }
                    other => return Err(unknown(other, escape)),
                }
            }
            ch => out.push(ch),
        }
    }
    Err("the string has no closing quote; write \\\" for a quote inside it".into())
}

/// Where the string quoted at the start of `text` ends, the byte offset
/// just past its closing quote, a backslash taking the character after it
/// whether or not [`unquote`] accepts the escape; `None` when `text`
/// doesn't open with a double quote or the quote isn't closed. For a
/// caller that splits a line before the grammar reads each part, so a bad
/// escape is reported as one (by [`unquote`]) instead of moving the split.
pub fn end(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    while let Some((at, ch)) = chars.next() {
        match ch {
            '"' => return Some(at + 1),
            '\\' => {
                chars.next()?;
            }
            _ => {}
        }
    }
    None
}

/// The character `{hex}` at the start of `rest` names, and how many octets
/// the braces and digits take.
fn code(rest: &str) -> Option<(char, usize)> {
    let body = rest.strip_prefix('{')?;
    let close = body.find('}')?;
    let digits = &body[..close];
    if digits.is_empty() || digits.len() > 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let ch = char::from_u32(u32::from_str_radix(digits, 16).ok()?)?;
    Some((ch, close + 2))
}

fn bad_code(at: usize) -> String {
    format!(
        "the \\u escape at character {at} of the string needs a character's code in hex \
         between braces, one to six digits: \\u{{9}}, \\u{{202e}}"
    )
}

fn unknown(escape: char, at: usize) -> String {
    format!(
        "unknown escape \\{escape} at character {at} of the string: a string takes \\\" for \
         a quote, \\\\ for a backslash and \\u{{..}} for a character by its code"
    )
}

#[cfg(test)]
#[path = "quoted_tests.rs"]
mod tests;
