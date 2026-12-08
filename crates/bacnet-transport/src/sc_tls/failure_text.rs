//! The TLS library's own text in a failed dial's message (#2909). What the
//! peer sent can be in it: a refused name lists every name the peer's
//! certificate carries, as the peer wrote it, neither escaped nor bounded,
//! so one certificate can put control characters, hidden ones and a few
//! hundred kilobytes into the message. The message keeps that text escaped
//! and cut, so no screen, log or report that shows it gets them.

/// The most characters of the library's text a message keeps, its escapes
/// counted.
pub(crate) const MAX_CHARS: usize = 512;

/// `text` with every character outside printable ASCII written as
/// `\u{..}`, cut where the result would pass [`MAX_CHARS`] characters. A
/// cut text ends with `… (N more characters)`, N counted in `text`.
pub(crate) fn bounded(text: &str) -> String {
    let mut shown = String::new();
    for (at, ch) in text.char_indices() {
        let before = shown.len();
        if matches!(ch, ' '..='~') {
            shown.push(ch);
        } else {
            shown.extend(ch.escape_unicode());
        }
        // Only ASCII is pushed, so the length in bytes is in characters.
        if shown.len() > MAX_CHARS {
            shown.truncate(before);
            let more = text[at..].chars().count();
            shown.push_str(&format!("… ({more} more characters)"));
            return shown;
        }
    }
    shown
}

#[cfg(test)]
#[path = "failure_text_tests.rs"]
mod tests;
