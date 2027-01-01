use super::*;

/// A read's text as `read` prints it.
fn format_read_value(
    format: &ValueFormat<'_>,
    property: PropertyIdentifier,
    index: Option<u32>,
    data: &[u8],
) -> String {
    read_value(format, property, index, data.to_vec()).text
}

#[test]
fn tags_formatter_preserves_names_values_and_shapes() {
    let semantic = [0x0a, 0, b'a'];
    let null = [0x0a, 0, b'a', 0];
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::TAGS,
            None,
            &[semantic.as_slice(), &null].concat()
        ),
        "[\"a\", \"a\"=null]"
    );
    assert_eq!(
        format_read_value(&formatter(AI), PropertyIdentifier::TAGS, Some(1), &null),
        "\"a\"=null"
    );
    assert_eq!(
        format_read_value(&formatter(AI), PropertyIdentifier::TAGS, None, &[]),
        "[]"
    );
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::TAGS,
            Some(0),
            &[0x21, 0]
        ),
        "0"
    );
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::TAGS,
            Some(1),
            &[0x0a, 0, b'\n', 0x72, 0, b'"']
        ),
        r#""\u{a}"="\"""#
    );
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::TAGS,
            Some(1),
            &[0x0a, 0, b'd', 0xa4, 126, 10, 8, 4]
        ),
        // As any date read shows it, its weekday included (#2993: Tags
        // show as the shared formatter shows them).
        "\"d\"=2026-10-08 Thu"
    );
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::TAGS,
            Some(1),
            &[0x0a, 0, b't', 0xb4, 12, 34, 56, 7]
        ),
        "\"t\"=12:34:56.07"
    );
    // A name that would imitate a write's two values stays inside its
    // quotes, as the shared formatter shows a Tags element (#2993).
    let tricky = [&[0x0d, 9, 0][..], b"x] -> [y", &[0x21, 3]].concat();
    assert_eq!(
        format_read_value(&formatter(AI), PropertyIdentifier::TAGS, Some(1), &tricky),
        r#""x] -> [y"=3"#
    );
}

/// A Tags element's value of each primitive a NameValue holds, as `read`
/// shows it since Tags went through the shared formatter (#2993), beside
/// the form it printed before (`format_property_value`, and serde_json for
/// a string). Most are unchanged; six now read as any read shows the type:
/// an octet string in hex, an enumeration in the value grammar's explicit
/// form (a Tags value has no enumeration to name it by, and a bare `3`
/// would read back as an Unsigned, #3046), a date with its weekday, an
/// unspecified date or time in words, and an object as the browser labels
/// it.
#[test]
fn tags_values_of_each_type_show_as_the_shared_formatter_shows_them() {
    // (the value's application encoding, `read` now, `read` before #2993)
    let cases: [(&[u8], &str, &str); 19] = [
        (&[0x00], "null", "null"),
        (&[0x11], "true", "true"),
        (&[0x10], "false", "false"),
        (&[0x21, 3], "3", "3"),
        (&[0x31, 0xFB], "-5", "-5"),
        (&[0x44, 0x42, 0x91, 0, 0], "72.5", "72.5"),
        (&[0x44, 0xC1, 0x20, 0, 0], "-10", "-10"),
        (&[0x55, 0x08, 0x3F, 0xF4, 0, 0, 0, 0, 0, 0], "1.25", "1.25"),
        (&[0x72, 0, b'x'], "\"x\"", "\"x\""),
        (&[0x82, 0x05, 0xA0], "bits(101)", "bits(101)"),
        (&[0xA4, 0xFF, 10, 8, 0xFF], "*-10-08", "*-10-08"),
        (&[0xB4, 12, 34, 56, 7], "12:34:56.07", "12:34:56.07"),
        (&[0xB4, 12, 34, 56, 0xFF], "12:34:56.*", "12:34:56.*"),
        // Changed: each as any read of its type shows it.
        (&[0x62, 0x01, 0xAB], "0x01ab", "[01 ab]"),
        (&[0x91, 3], "enumerated:3", "enumerated(3)"),
        (&[0xA4, 126, 10, 8, 4], "2026-10-08 Thu", "2026-10-08"),
        (&[0xA4, 0xFF, 0xFF, 0xFF, 0xFF], "any date", "*-*-*"),
        (&[0xB4, 0xFF, 0xFF, 0xFF, 0xFF], "any time", "*:*:*.*"),
        (&[0xC4, 0, 0, 0, 1], "analog-input 1", "ANALOG_INPUT:1"),
    ];
    for (value, now, before) in cases {
        let element = [&[0x0a, 0, b'v'][..], value].concat();
        assert_eq!(
            format_read_value(&formatter(AI), PropertyIdentifier::TAGS, Some(1), &element),
            format!("\"v\"={now}"),
            "before #2993: \"v\"={before}"
        );
    }
}

#[test]
fn tags_formatter_reports_whole_failure_and_preserves_other_formatters() {
    let valid = [0x0a, 0, b'a'];
    for (index, bytes) in [
        (None, [valid.as_slice(), &[0x0a, 0, 255]].concat()),
        (Some(1), [valid.as_slice(), &valid].concat()),
        (Some(0), vec![0x21, 1, 0]),
        (Some(1), vec![]),
        (
            None,
            vec![0x0a, 0, b'a', 0xa4, 126, 10, 8, 4, 0xb4, 12, 34, 56, 7],
        ),
    ] {
        assert_eq!(
            format_read_value(&formatter(AI), PropertyIdentifier::TAGS, index, &bytes),
            format!(
                "[invalid Tags] [raw {}]",
                bacnet_types::hex::Hex::lower(&bytes).separated(' ')
            )
        );
    }
    // Any other property goes through the shared formatter.
    let value = [0x21, 42];
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::PRESENT_VALUE,
            None,
            &value
        ),
        "42"
    );
}

/// Read values are named for their object and property (#2078): an
/// enumeration by name, bits by name, a binary state, and every element of
/// a long list, which the compact places would cut short.
#[test]
fn read_values_go_through_the_shared_formatter() {
    let event_state = [0x91, 0x02];
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::EVENT_STATE,
            None,
            &event_state
        ),
        "offnormal"
    );
    let flags = [0x82, 0x04, 0x40];
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::STATUS_FLAGS,
            None,
            &flags
        ),
        "fault"
    );
    assert_eq!(
        format_read_value(
            &formatter(ObjectType::BINARY_INPUT),
            PropertyIdentifier::PRESENT_VALUE,
            None,
            &[0x91, 0x01]
        ),
        "active"
    );
    let list: Vec<u8> = (0..10u8).flat_map(|n| [0x21, n]).collect();
    assert_eq!(
        format_read_value(&formatter(AI), PropertyIdentifier::DESCRIPTION, None, &list),
        "[0, 1, 2, 3, 4, 5, 6, 7, 8, 9]"
    );
    // A REAL keeps every digit.
    let real = [0x44, 0x42, 0x55, 0x22, 0x22];
    assert_eq!(
        format_read_value(
            &formatter(AI),
            PropertyIdentifier::PRESENT_VALUE,
            None,
            &real
        ),
        "53.283333"
    );
}

/// List items split as the property's constructed elements, or as
/// application values with the undecodable tail kept as hex.
#[test]
fn list_items_split_by_element_or_value() {
    let format = formatter(ObjectType::DEVICE);
    let stamps = [0x19, 0x07, 0x19, 0x09];
    assert_eq!(
        format_items(
            &formatter(AI),
            PropertyIdentifier::EVENT_TIME_STAMPS,
            &stamps
        ),
        (vec!["seq 7".to_string(), "seq 9".to_string()], None)
    );
    assert_eq!(
        format_items(
            &format,
            PropertyIdentifier::DESCRIPTION,
            &[0x21, 0x05, 0xFF]
        ),
        (vec!["5".to_string()], Some("[raw ff]".to_string()))
    );
}

const AI: ObjectType = ObjectType::ANALOG_INPUT;
