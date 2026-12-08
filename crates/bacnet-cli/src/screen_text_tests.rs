use super::*;

/// Controls other than a line feed or a tab, line separators and hidden
/// format characters are written as code points; letters of any script,
/// quotes and backslashes pass as they are.
#[test]
fn hostile_characters_are_written_as_code_points() {
    assert_eq!(
        printable("a\u{1b}[2Jb\rc\u{7}d\u{2028}e\u{202e}f\u{200b}g"),
        r"a\u{1b}[2Jb\u{d}c\u{7}d\u{2028}e\u{202e}f\u{200b}g"
    );
    let kept = "line one\n\tline two: C:\\cfg \"Zürich\" \u{430}";
    assert_eq!(printable(kept), kept);
}

/// A long text is cut at the bound, escapes counted, and says how much
/// was left out; an escape is never cut in half.
#[test]
fn a_long_text_is_cut_and_counted() {
    let whole = "é".repeat(MAX_CHARS);
    assert_eq!(printable(&whole), whole);
    assert_eq!(
        printable(&"é".repeat(MAX_CHARS + 7)),
        format!("{whole}… (7 more characters)")
    );
    // Six characters an escape: 682 fit in 4,096, and 318 are left out.
    let cut = printable(&"\u{1b}".repeat(1_000));
    assert_eq!(
        cut,
        format!("{}… (318 more characters)", r"\u{1b}".repeat(682))
    );
}

/// One character past the bound is one, not "1 more characters".
#[test]
fn one_character_left_out_is_one() {
    let whole = "a".repeat(MAX_CHARS);
    assert_eq!(
        printable(&format!("{whole}b")),
        format!("{whole}… (1 more character)")
    );
}

/// On one line, a line feed and a tab are written as code points too, so
/// a peer's text can't start a line of the report's own; the rest is as
/// [`printable()`] writes it.
#[test]
fn one_line_keeps_the_text_on_its_line() {
    assert_eq!(
        one_line("reason\n  Hint: fake\tline\u{1b}[2J \"Zürich\""),
        r#"reason\u{a}  Hint: fake\u{9}line\u{1b}[2J "Zürich""#
    );
    let lines = one_line(&"\n".repeat(10_000));
    assert!(!lines.contains('\n'));
    assert!(lines.ends_with(" more characters)"), "{lines}");
}
