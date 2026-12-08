//! Text a peer chose, made safe to keep in a message (#2909): a hub's NAK
//! reason, a WebSocket close reason, a certificate's subject, issuer and
//! names, and the TLS library's text about a peer's certificate. Messages
//! reach terminals, logs, Python exceptions and MCP errors, so such text is
//! escaped and bounded here, once, before a message keeps it.
//!
//! Each character is written as [`char::escape_default`] writes it:
//! printable ASCII as it is, except `"`, `'` and `\`, which take a
//! backslash; tab, carriage return and line feed as `\t`, `\r` and `\n`;
//! anything else as `\u{..}`. What is kept is printable ASCII on one line,
//! so it can't move a cursor, hide or reorder what follows, start a line of
//! its own, close a quote around it, or pass for other letters.

use std::fmt::{self, Write as _};

/// A peer's text, escaped and cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Escaped {
    /// The escaped text kept: printable ASCII only.
    pub(crate) text: String,
    /// How many characters of the peer's text the cut left out; 0 when it
    /// is whole.
    pub(crate) more: usize,
}

/// `value`'s text, escaped, cut before the escaped text would pass `limit`
/// characters. No escape is split.
pub(crate) fn escaped(value: &(impl fmt::Display + ?Sized), limit: usize) -> Escaped {
    // A sink, so a long text is never built whole before the cut.
    struct Sink {
        kept: Escaped,
        limit: usize,
    }
    impl fmt::Write for Sink {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            for ch in s.chars() {
                if self.kept.more > 0 {
                    self.kept.more += 1;
                    continue;
                }
                let escape = ch.escape_default();
                // Only ASCII is kept, so its length in bytes is in characters.
                if self.kept.text.len() + escape.len() > self.limit {
                    self.kept.more = 1;
                } else {
                    self.kept.text.extend(escape);
                }
            }
            Ok(())
        }
    }
    let mut sink = Sink {
        kept: Escaped {
            text: String::new(),
            more: 0,
        },
        limit,
    };
    // The sink never fails; a value whose Display fails part way keeps
    // what it wrote.
    let _ = write!(sink, "{value}");
    sink.kept
}

/// [`escaped()`] as one text: a cut one ends with `… (N more characters)`.
pub(crate) fn bounded(value: &(impl fmt::Display + ?Sized), limit: usize) -> String {
    let Escaped { mut text, more } = escaped(value, limit);
    match more {
        0 => {}
        1 => text.push_str("… (1 more character)"),
        more => {
            let _ = write!(text, "… ({more} more characters)");
        }
    }
    text
}

/// `name` in double quotes, cut at `chars` of its characters and escaped,
/// with `…` after the closing quote when it was cut: as the CLI's
/// connection doctor shows the names a certificate carries.
#[cfg(feature = "sc-tls")]
pub(crate) fn quoted(name: &str, chars: usize) -> String {
    let (kept, cut) = match name.char_indices().nth(chars) {
        Some((end, _)) => (&name[..end], true),
        None => (name, false),
    };
    let mut text = String::from('"');
    text.extend(kept.chars().flat_map(char::escape_default));
    text.push('"');
    if cut {
        text.push('…');
    }
    text
}

#[cfg(test)]
#[path = "peer_text_tests.rs"]
mod tests;
