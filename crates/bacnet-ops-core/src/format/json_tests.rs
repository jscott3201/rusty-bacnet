use super::*;

use proptest::prelude::*;
use serde_json::{Value, json};

/// `text` as one JSON string, compact and pretty alike.
fn string(text: &str) -> String {
    let compact = compact(text).unwrap();
    assert_eq!(
        pretty(text).unwrap(),
        compact,
        "a lone string has no layout"
    );
    compact
}

/// The JSON escape of the UTF-16 code units `hex` names, as the writer
/// writes it: `esc(&["202e"])` is a backslash, `u` and `202e`. (Spelled
/// out this way so the test's source holds no unsafe character.)
fn esc(hex: &[&str]) -> String {
    hex.iter().map(|unit| format!(r"\u{unit}")).collect()
}

/// The first character in `json` a terminal would act on or hide, but the
/// newlines of the pretty layout: JSON can't hold a raw one in a string.
fn any_raw_unsafe(json: &str) -> Option<char> {
    json.chars()
        .find(|&ch| ch != '\n' && is_unsafe_on_screen(ch))
}

/// One character of each class comes out as `\uXXXX`, in lowercase hex as
/// serde_json writes its own: DEL, the C1 controls (U+009B is a CSI on
/// some terminals), the line and paragraph separators, the bidirectional
/// marks, embeddings, overrides and isolates, and the zero-width and other
/// invisible format characters.
#[test]
fn each_class_of_unsafe_character_is_escaped() {
    let cases = [
        // DEL and the C1 range's ends and its CSI.
        ('\u{7f}', "007f"),
        ('\u{80}', "0080"),
        ('\u{85}', "0085"),
        ('\u{9b}', "009b"),
        ('\u{9f}', "009f"),
        // Line and paragraph separators.
        ('\u{2028}', "2028"),
        ('\u{2029}', "2029"),
        // Bidirectional controls.
        ('\u{61c}', "061c"),
        ('\u{200e}', "200e"),
        ('\u{200f}', "200f"),
        ('\u{202a}', "202a"),
        ('\u{202b}', "202b"),
        ('\u{202c}', "202c"),
        ('\u{202d}', "202d"),
        ('\u{202e}', "202e"),
        ('\u{2066}', "2066"),
        ('\u{2067}', "2067"),
        ('\u{2068}', "2068"),
        ('\u{2069}', "2069"),
        // Zero-width and other invisible format characters.
        ('\u{ad}', "00ad"),
        ('\u{200b}', "200b"),
        ('\u{200c}', "200c"),
        ('\u{2060}', "2060"),
        ('\u{feff}', "feff"),
        ('\u{fe0f}', "fe0f"),
        ('\u{3164}', "3164"),
    ];
    for (ch, hex) in cases {
        assert_eq!(
            string(&format!("a{ch}b")),
            format!("\"a{}b\"", esc(&[hex])),
            "U+{:04X}",
            u32::from(ch)
        );
    }
}

/// An unsafe character above U+FFFF comes out as a UTF-16 surrogate pair,
/// the only form JSON has for it, and reads back as one character.
#[test]
fn an_unsafe_supplementary_character_is_a_surrogate_pair() {
    for (ch, pair) in [
        // A tag character and a variation selector from plane 14, and a
        // musical format character.
        ('\u{e0001}', ["db40", "dc01"]),
        ('\u{e0100}', ["db40", "dd00"]),
        ('\u{1d173}', ["d834", "dd73"]),
    ] {
        let json = string(&format!("x{ch}"));
        assert_eq!(
            json,
            format!("\"x{}\"", esc(&pair)),
            "U+{:04X}",
            u32::from(ch)
        );
        assert_eq!(
            serde_json::from_str::<String>(&json).unwrap(),
            format!("x{ch}")
        );
    }
}

/// Ordinary text outside ASCII stays as it is: accents, CJK, Hangul,
/// emoji, an emoji family whose zero width joiner a screen keeps, a
/// combining mark and a no-break space.
#[test]
fn ordinary_text_stays_literal() {
    for text in [
        "Zon\u{e9} caf\u{e9}",
        "\u{7a7a}\u{8c03}\u{673a}\u{7ec4}",
        "\u{c628}\u{b3c4}",
        "\u{1f321} \u{1f600}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        "e\u{301}",
        "\u{a0}no-break",
    ] {
        assert_eq!(string(text), format!("\"{text}\""), "{text}");
    }
}

/// The controls below U+0020 keep serde_json's own escapes; `"` and `\`
/// too.
#[test]
fn low_controls_quote_and_backslash_keep_serde_json_escapes() {
    let text = "a\n\t\r\u{8}\u{c}\u{1b}[2J\u{0}\"\\";
    assert_eq!(string(text), serde_json::to_string(text).unwrap());
    let escapes = format!(
        r#""a\n\t\r\b\f{}[2J{}\"\\""#,
        esc(&["001b"]),
        esc(&["0000"])
    );
    assert_eq!(string(text), escapes);
}

/// Every string of a document is escaped, object keys included, in either
/// layout, and each layout reads back to the document it was given.
#[test]
fn keys_and_nested_strings_are_escaped_and_read_back() {
    let document = json!({
        "name\u{202e}": "High\u{202e} 1",
        "list": ["\u{9b}2J", {"deep": "\u{7f}"}],
        "count": 3,
        "ratio": 0.5,
        "none": null,
        "flag": true,
    });
    for layout in [Layout::Pretty, Layout::Compact] {
        let mut out = Vec::new();
        write(&mut out, &document, layout).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert_eq!(any_raw_unsafe(&text), None, "{text}");
        let key = format!("\"name{}\"", esc(&["202e"]));
        assert!(text.contains(&key), "{text}");
        let csi = format!("\"{}2J\"", esc(&["009b"]));
        assert!(text.contains(&csi), "{text}");
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), document);
    }
}

/// With nothing to escape, each layout is serde_json's own byte for byte,
/// so the writer only adds escapes and lays out as before.
#[test]
fn layouts_match_serde_json_when_nothing_is_unsafe() {
    #[derive(Serialize)]
    struct Found<'a> {
        instance: u32,
        name: &'a str,
        tags: Vec<&'a str>,
        empty: Vec<u8>,
        nested: Value,
    }
    let found = Found {
        instance: 4_194_302,
        name: "Zone \"A\"\n\u{7a7a}\u{8c03} \u{1f600}",
        tags: vec!["one", "two"],
        empty: Vec::new(),
        nested: json!({"a": [1, 2.5, -3], "b": {}, "c": []}),
    };
    assert_eq!(
        pretty(&found).unwrap(),
        serde_json::to_string_pretty(&found).unwrap()
    );
    assert_eq!(
        compact(&found).unwrap(),
        serde_json::to_string(&found).unwrap()
    );
}

/// A raw fragment (a `RawValue`, from serde_json's `raw_value` feature,
/// which these tests turn on and any crate in a build may) is escaped as a
/// string is: its unsafe characters stand only inside its strings, and the
/// whitespace between its tokens stays as it is.
#[test]
fn a_raw_fragment_is_escaped_as_a_string_is() {
    use serde_json::value::RawValue;

    #[derive(Serialize)]
    struct Holder {
        raw: Box<RawValue>,
    }
    let text = format!(
        "{{\"name\":\n\t\"High{}1{}\", \"n\": [1,\r\n 2]}}",
        '\u{202e}', '\u{e0001}'
    );
    let raw = RawValue::from_string(text.clone()).unwrap();
    for layout in [Layout::Pretty, Layout::Compact] {
        let mut out = Vec::new();
        write(&mut out, &Holder { raw: raw.clone() }, layout).unwrap();
        let json = String::from_utf8(out).unwrap();
        for unsafe_char in ['\u{202e}', '\u{e0001}'] {
            assert!(!json.contains(unsafe_char), "{json:?}");
        }
        let escaped = format!("High{}1{}", esc(&["202e"]), esc(&["db40", "dc01"]));
        assert!(json.contains(&escaped), "{json:?}");
        assert!(
            json.contains(":\n\t") && json.contains(",\r\n 2"),
            "{json:?}"
        );
        let back: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(back["raw"], serde_json::from_str::<Value>(&text).unwrap());
    }
}

/// A raw fragment that breaks serde_json's contract (one built without
/// its check) still passes no control but JSON's whitespace: ESC and a C0
/// control come out escaped, tab, line feed and carriage return as they
/// are.
#[test]
fn an_unchecked_raw_fragment_passes_only_json_whitespace() {
    let fragment = format!("{}[2J{}\t\n\r", '\u{1b}', '\u{7}');
    let mut out = Vec::new();
    Escaping(CompactFormatter)
        .write_raw_fragment(&mut out, &fragment)
        .unwrap();
    let written = String::from_utf8(out).unwrap();
    assert_eq!(
        written,
        format!("{}[2J{}\t\n\r", esc(&["001b"]), esc(&["0007"]))
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Any string, every Unicode scalar a candidate (controls, format and
    /// private-use characters and unassigned code points included), comes
    /// out with no unsafe character raw and reads back as itself, as a
    /// value and as a key.
    #[test]
    fn any_string_reads_back_with_nothing_unsafe_raw(
        chars in prop::collection::vec(any::<char>(), 0..48)
    ) {
        let text: String = chars.into_iter().collect();
        let document = json!({ text.clone(): [text.clone()] });
        for layout in [Layout::Pretty, Layout::Compact] {
            let mut out = Vec::new();
            write(&mut out, &document, layout).unwrap();
            let json = String::from_utf8(out).unwrap();
            prop_assert_eq!(any_raw_unsafe(&json), None);
            prop_assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), document.clone());
        }
    }
}
