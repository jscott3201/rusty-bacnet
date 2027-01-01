//! An error's text as the CLI prints it (#2909): a fatal error, and the
//! detail of a failed `sc-check --connect`. Parts of it can come from a
//! peer, such as a TLS library's refusal or a hub's reason for a NAK, so
//! the printer writes each character that could move the cursor, or
//! reorder or hide the text around it, as `\u{..}`, and cuts a text long
//! enough to flood the terminal. The transport bounds what a peer sends at
//! the source; this is the last line, for whatever else reaches it.

use bacnet_types::text::{breaks_line, is_hidden_on_screen};

/// The most characters an error prints, its escapes counted.
pub(crate) const MAX_CHARS: usize = 4096;

/// `text` with each control other than a line feed or a tab, each line or
/// paragraph separator and each character a screen hides written as
/// `\u{..}`, cut where the result would pass [`MAX_CHARS`] characters. A
/// cut text ends with `… (N more characters)`, N counted in `text`. Other
/// characters, letters of any script among them, pass as they are: a path
/// or a name in the user's own language stays readable.
pub(crate) fn printable(text: &str) -> String {
    shown(text, true)
}

/// [`printable()`] for a text printed on one line of a report: a line feed
/// and a tab are written as `\u{..}` too, so the text can't start a line
/// that passes for one of the report's own. Only `sc-check --connect`'s
/// report, an `sc-tls` build's, prints one.
#[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
pub(crate) fn one_line(text: &str) -> String {
    shown(text, false)
}

fn shown(text: &str, lines: bool) -> String {
    let mut shown = String::new();
    let mut count = 0;
    for (at, ch) in text.char_indices() {
        let kept = if matches!(ch, '\n' | '\t') {
            lines
        } else {
            !(breaks_line(ch) || is_hidden_on_screen(ch))
        };
        let width = if kept { 1 } else { ch.escape_unicode().len() };
        if count + width > MAX_CHARS {
            match text[at..].chars().count() {
                1 => shown.push_str("… (1 more character)"),
                more => shown.push_str(&format!("… ({more} more characters)")),
            }
            return shown;
        }
        count += width;
        if kept {
            shown.push(ch);
        } else {
            shown.extend(ch.escape_unicode());
        }
    }
    shown
}

#[cfg(test)]
#[path = "screen_text_tests.rs"]
mod tests;
