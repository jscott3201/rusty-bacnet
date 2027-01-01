//! A peer's text in a message (#2909): escaped to printable ASCII on one
//! line, and cut with a count of what was left out.

use super::*;

/// Printable ASCII passes as it is, but for the quote, the apostrophe and
/// the backslash; tab, carriage return and line feed take their short
/// escapes; every other character, a control, a hidden format character
/// or a letter from another script, is written as its code point.
#[test]
fn only_printable_ascii_passes_as_it_is() {
    assert_eq!(
        bounded("certificate not valid for name hub.example", 512),
        "certificate not valid for name hub.example"
    );
    assert_eq!(
        bounded(
            "a\u{1b}[2Jb\u{202e}c\u{200b}d\ne\u{430}f\u{7f}g\u{9b}h",
            512
        ),
        r"a\u{1b}[2Jb\u{202e}c\u{200b}d\ne\u{430}f\u{7f}g\u{9b}h"
    );
    assert_eq!(
        bounded("say \"x\", it's a\\b\tc\rd", 512),
        r#"say \"x\", it\'s a\\b\tc\rd"#
    );
}

/// A long text is cut at the bound, escapes counted, and says how much of
/// it was left out: one character is one, not "1 more characters".
#[test]
fn a_long_text_is_cut_and_counted() {
    let short = "a".repeat(64);
    assert_eq!(bounded(&short, 64), short);
    assert_eq!(escaped(&short, 64).more, 0);

    let long = "a".repeat(164);
    assert_eq!(
        bounded(&long, 64),
        format!("{short}… (100 more characters)")
    );
    let one = "a".repeat(65);
    assert_eq!(bounded(&one, 64), format!("{short}… (1 more character)"));
    assert_eq!(
        escaped(&one, 64),
        Escaped {
            text: short,
            more: 1
        }
    );

    // An escape is never cut in half: six characters each, so 10 fit in a
    // bound of 64 and the 11th starts what is left out.
    let escapes = "\u{1b}".repeat(200);
    let cut = bounded(&escapes, 64);
    assert_eq!(
        cut,
        format!("{}… (190 more characters)", r"\u{1b}".repeat(10))
    );
    assert!(!cut.contains('\u{1b}'));
}

/// A value written in pieces is cut and counted across them, and what is
/// kept never grows past the bound however long the value is.
#[test]
fn a_value_written_in_pieces_is_cut_once() {
    struct Pieces;
    impl fmt::Display for Pieces {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("ab")?;
            for _ in 0..40 {
                f.write_str("\n")?;
            }
            f.write_str(&"c".repeat(100_000))
        }
    }
    let kept = escaped(&Pieces, 20);
    assert_eq!(kept.text, format!("ab{}", r"\n".repeat(9)));
    assert_eq!(kept.more, 31 + 100_000);
}

/// A name is quoted and escaped whole up to its bound, and cut there with
/// `…` after the closing quote; a cut never splits a character.
#[cfg(feature = "sc-tls")]
#[test]
fn a_name_is_quoted_and_cut() {
    assert_eq!(quoted("hub.example", 64), "\"hub.example\"");
    assert_eq!(
        quoted("a\u{1b}[2J\"b\u{430}", 64),
        r#""a\u{1b}[2J\"b\u{430}""#
    );
    let at = "a".repeat(64);
    assert_eq!(quoted(&at, 64), format!("\"{at}\""));
    assert_eq!(quoted(&format!("{at}b"), 64), format!("\"{at}\"…"));
    assert_eq!(
        quoted(&"é".repeat(100), 64),
        format!("\"{}\"…", r"\u{e9}".repeat(64))
    );
}
