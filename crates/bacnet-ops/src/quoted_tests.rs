use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::text::{breaks_line, is_hidden_on_screen};
use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use super::*;
use crate::format::{Floats, StateTexts, ValueFormat, clean_text, format_property_value};
use crate::parse::{parse_value, parse_value_for, parse_value_with_priority};
use crate::write::Priority;

/// A string as the property formatter shows it, as a Description.
fn shown(text: &str) -> String {
    let texts = StateTexts::default();
    let format = ValueFormat::new(ObjectType::ANALOG_VALUE, &texts, Floats::Exact);
    let value = PropertyValue::CharacterString(text.into());
    format.element(PropertyIdentifier::DESCRIPTION, &value)
}

fn string(value: Result<PropertyValue, String>) -> String {
    match value {
        Ok(PropertyValue::CharacterString(text)) => text,
        other => panic!("expected a CharacterString, got {other:?}"),
    }
}

/// A quote can't end the string early: the issue's line shows one value,
/// not two.
#[test]
fn a_quote_and_a_backslash_are_escaped() {
    assert_eq!(shown(r#"x" -> "safe"#), r#""x\" -> \"safe""#);
    assert_eq!(shown(r"C:\temp"), r#""C:\\temp""#);
    assert_eq!(shown(""), r#""""#);
    assert_eq!(shown("Zone 2"), r#""Zone 2""#);
    // The formatter without a property writes the same form.
    let value = PropertyValue::CharacterString(r#"a"b\c"#.into());
    assert_eq!(format_property_value(&value), r#""a\"b\\c""#);
}

/// A shown value reads back as the string it shows.
#[test]
fn a_shown_value_reads_back() {
    for text in [r#"x" -> "safe"#, r"C:\temp", r"\\server\share", "", r#"\""#] {
        assert_eq!(string(parse_value(&shown(text))), text);
        let typed = parse_value_for(
            ObjectType::ANALOG_VALUE,
            PropertyIdentifier::DESCRIPTION,
            None,
            &shown(text),
        );
        assert_eq!(string(typed), text);
    }
}

/// A control character, a separator and an invisible format character
/// show as `\u{..}`, so none reaches a screen and the cleaners that run
/// as a screen shows text have nothing left to change; the zero width
/// joiner stays, as the screens keep it.
#[test]
fn controls_and_format_characters_show_by_their_code() {
    let text = "a\nb\tc\u{1b}[2Jd\u{7f}\u{9b}e\u{202e}f\u{2066}g\u{200b}h\u{2028}i";
    let quoted = shown(text);
    assert_eq!(
        quoted,
        r#""a\u{a}b\u{9}c\u{1b}[2Jd\u{7f}\u{9b}e\u{202e}f\u{2066}g\u{200b}h\u{2028}i""#
    );
    assert_eq!(clean_text(&quoted), quoted);
    assert_eq!(string(parse_value(&quoted)), text);
    let family = "\u{1F468}\u{200D}\u{1F469}";
    assert_eq!(shown(family), format!("\"{family}\""));
    // Any character may be written by its code, in either case.
    assert_eq!(string(parse_value(r#""\u{41}\u{E9}\u{1F600}""#)), "Aé😀");
}

/// A backslash before anything but a quote, a backslash or `u{..}` is
/// refused, naming where it is, as is a string with no closing quote.
#[test]
fn an_unknown_escape_or_an_open_string_is_refused() {
    let error = parse_value(r#""C:\temp""#).unwrap_err();
    assert!(
        error.contains(r"unknown escape \t at character 4"),
        "{error}"
    );
    for (text, at) in [
        (r#""\u""#, 2),
        (r#""\u{}""#, 2),
        (r#""ab\u{zz}""#, 4),
        (r#""\u{1234567}""#, 2),
        (r#""\u{d800}""#, 2),
        (r#""\u{110000}""#, 2),
        (r#""\u{41""#, 2),
    ] {
        let error = parse_value(text).unwrap_err();
        assert!(
            error.contains(&format!("\\u escape at character {at}")),
            "{text}: {error}"
        );
    }
    for open in [r#""abc"#, r#""abc\""#, r#"""#, r#""abc\"#] {
        let error = parse_value(open).unwrap_err();
        assert!(error.contains("no closing quote"), "{open}: {error}");
    }
    // Text after the closing quote isn't part of the string, and isn't
    // dropped.
    let error = parse_value(r#""a"b""#).unwrap_err();
    assert!(
        error.contains("after the string's closing quote"),
        "{error}"
    );
}

/// A priority follows the closing quote; an escaped quote or an `@`
/// inside the string doesn't end it.
#[test]
fn a_priority_follows_the_closing_quote() {
    let (value, priority) = parse_value_with_priority(r#""a\"@b"@8"#).unwrap();
    assert_eq!(string(Ok(value)), r#"a"@b"#);
    assert_eq!(priority, Some(Priority::MANUAL_OPERATOR));
    let (value, priority) = parse_value_with_priority(r#""x\\"@3"#).unwrap();
    assert_eq!(string(Ok(value)), r"x\");
    assert_eq!(priority.map(Priority::get), Some(3));
    let (value, priority) = parse_value_with_priority(r#""a@b""#).unwrap();
    assert_eq!(string(Ok(value)), "a@b");
    assert_eq!(priority, None);
}

/// [`unquote`] says where the string ends, for a caller reading what
/// follows.
#[test]
fn unquote_returns_where_the_string_ends() {
    assert_eq!(unquote(r#""a\"b",x"#), Ok((r#"a"b"#.into(), 6)));
    assert_eq!(unquote(r#""é","#), Ok(("é".into(), 4)));
    assert!(unquote("abc").is_err());
    // [`end`] finds the same closing quote, past an escape it doesn't
    // judge, so a splitter leaves a bad escape for the grammar to name.
    assert_eq!(end(r#""a\"b",x"#), Some(6));
    assert_eq!(end(r#""C:\temp, x=1",y"#), Some(14));
    for open in ["abc", r#""abc"#, r#""a\"#, r#""a\""#, ""] {
        assert_eq!(end(open), None, "{open}");
    }
}

/// Characters a random pick rarely lands on: NUL, NEL (a C1 control), the
/// zero width joiner, U+2065 (unassigned, default ignorable), the language
/// tag, the scalars either side of the surrogates, the last scalar, and a
/// combining acute accent.
const EDGES: [char; 9] = [
    '\0',
    '\u{85}',
    '\u{200D}',
    '\u{2065}',
    '\u{E0001}',
    '\u{D7FF}',
    '\u{E000}',
    '\u{10FFFF}',
    '\u{301}',
];

/// `text` reads back from its quoted form, alone, through the formatter
/// and the grammar, and before a priority; the quoted form holds no
/// character [`quote`] escapes, so a screen has nothing to change in it.
fn round_trips(text: &str) -> Result<(), TestCaseError> {
    let quoted = quote(text);
    prop_assert_eq!(unquote(&quoted), Ok((text.to_string(), quoted.len())));
    prop_assert_eq!(end(&format!("{quoted},x")), Some(quoted.len()));
    prop_assert_eq!(&shown(text), &quoted);
    prop_assert_eq!(string(parse_value(&quoted)), text);
    let (value, priority) = parse_value_with_priority(&format!("{quoted}@16")).unwrap();
    prop_assert_eq!(string(Ok(value)), text);
    prop_assert_eq!(priority, Some(Priority::LOWEST));
    let raw = quoted
        .chars()
        .find(|&ch| breaks_line(ch) || is_hidden_on_screen(ch));
    prop_assert_eq!(raw, None);
    prop_assert_eq!(clean_text(&quoted), quoted);
    Ok(())
}

/// Each edge character round-trips alone, at either end of a string, and
/// a combining mark at the start, with nothing before it to combine with.
#[test]
fn edge_characters_round_trip() {
    for ch in EDGES {
        for text in [ch.to_string(), format!("{ch}a"), format!("a{ch}")] {
            round_trips(&text).unwrap_or_else(|e| panic!("U+{:04X}: {e}", u32::from(ch)));
        }
    }
    round_trips("\u{301}\"x\"").unwrap();
}

/// Every hidden code point ([`HIDDEN`](bacnet_types::text::HIDDEN), which
/// holds every default-ignorable one) shows by its code but the zero
/// width joiner, and every control and separator does.
#[test]
fn every_hidden_code_point_and_control_is_escaped() {
    let ranges = bacnet_types::text::HIDDEN.iter().chain(&[
        ('\0', '\u{1F}'),
        ('\u{7F}', '\u{9F}'),
        ('\u{2028}', '\u{2029}'),
    ]);
    for &(low, high) in ranges {
        for ch in (low..=high).filter(|&ch| ch != '\u{200D}') {
            let code = format!("\\u{{{:x}}}", u32::from(ch));
            assert_eq!(
                quote(&ch.to_string()),
                format!("\"{code}\""),
                "U+{:04X}",
                u32::from(ch)
            );
        }
    }
    assert_eq!(quote("ad\u{2065}min"), r#""ad\u{2065}min""#);
}

/// A string reads back from more than one spelling (a character by its
/// code with or without leading zeros, up to six digits, or as itself);
/// [`quote`] always writes one, so a shown value is made from the bytes,
/// never from text typed in another spelling.
#[test]
fn a_string_has_many_spellings_and_one_shown_form() {
    for spelling in [r#""A""#, r#""\u{41}""#, r#""\u{0041}""#, r#""\u{000041}""#] {
        assert_eq!(
            unquote(spelling),
            Ok(("A".into(), spelling.len())),
            "{spelling}"
        );
    }
    assert_eq!(quote("A"), r#""A""#);
    // Seven digits are refused, leading zeros or not.
    let error = parse_value(r#""\u{0000041}""#).unwrap_err();
    assert!(error.contains(r"\u escape at character 2"), "{error}");
    // Positions count a valid escape's every character.
    let error = parse_value(r#""\u{41}\q""#).unwrap_err();
    assert!(
        error.contains(r"unknown escape \q at character 8"),
        "{error}"
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    /// Any string of up to 64 characters, every Unicode scalar a candidate
    /// (controls, format and private-use characters and unassigned code
    /// points included, which `any::<String>()` leaves out) and the
    /// [`EDGES`] picked often, round-trips ([`round_trips`]).
    #[test]
    fn any_string_round_trips(
        chars in prop::collection::vec(
            prop_oneof![any::<char>(), prop::sample::select(EDGES.to_vec())],
            0..64,
        )
    ) {
        round_trips(&chars.into_iter().collect::<String>())?;
    }
}
