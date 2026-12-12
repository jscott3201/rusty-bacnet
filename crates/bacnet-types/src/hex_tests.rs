use super::*;
use proptest::prelude::*;

/// The text `format!` gives, one `{:02x}` per octet: what every site wrote
/// before #2926.
fn reference(octets: &[u8], upper: bool, separator: &str) -> String {
    octets
        .iter()
        .map(|octet| {
            if upper {
                format!("{octet:02X}")
            } else {
                format!("{octet:02x}")
            }
        })
        .collect::<Vec<_>>()
        .join(separator)
}

#[test]
fn each_written_form_is_pinned() {
    let octets = [0x00, 0x0a, 0xff, 0x1b];
    assert_eq!(Hex::lower(&octets).to_string(), "000aff1b");
    assert_eq!(Hex::upper(&octets).to_string(), "000AFF1B");
    assert_eq!(
        Hex::lower(&octets).separated(':').to_string(),
        "00:0a:ff:1b"
    );
    assert_eq!(
        Hex::upper(&octets).separated('-').to_string(),
        "00-0A-FF-1B"
    );
    assert_eq!(
        Hex::lower(&octets).separated(' ').to_string(),
        "00 0a ff 1b"
    );
    // A separator of more than one UTF-8 byte.
    assert_eq!(Hex::lower(&[1, 2]).separated('·').to_string(), "01·02");
    for empty in [Hex::lower(&[]), Hex::upper(&[]).separated(':')] {
        assert_eq!(empty.to_string(), "");
    }
    assert_eq!(Hex::lower(&[7]).separated(':').to_string(), "07");
}

/// Past the writer's 64-byte buffer, the text goes out in pieces and stays
/// whole.
#[test]
fn long_octet_strings_are_written_whole() {
    let octets: Vec<u8> = (0..=255).collect();
    for (hex, upper, separator) in [
        (Hex::lower(&octets), false, ""),
        (Hex::upper(&octets), true, ""),
        (Hex::lower(&octets).separated(':'), false, ":"),
        (Hex::upper(&octets).separated('€'), true, "€"),
    ] {
        assert_eq!(hex.to_string(), reference(&octets, upper, separator));
    }
}

#[cfg(feature = "alloc")]
#[test]
fn the_owned_forms_match_the_display() {
    assert_eq!(encode(&[0xde, 0xad, 0xbe, 0xef]), "deadbeef");
    assert_eq!(encode_upper(&[0xde, 0xad, 0xbe, 0xef]), "DEADBEEF");
    assert_eq!(encode(&[]), "");
    assert_eq!(decode_vec("DEADbeef"), Ok(vec![0xde, 0xad, 0xbe, 0xef]));
    assert_eq!(decode_vec("abc"), Err(HexError::OddLength));
    assert_eq!(decode_vec(""), Err(HexError::Empty));
    assert_eq!(decode_separated_vec("de:AD", ':'), Ok(vec![0xde, 0xad]));
    assert_eq!(decode_separated_vec("de:A", ':'), Err(HexError::OddLength));
    assert_eq!(
        decode_separated_vec("de:", ':'),
        Err(HexError::Separator { offset: 2 })
    );
    assert_eq!(
        decode_separated_vec("+e:ad", ':'),
        Err(HexError::InvalidDigit { offset: 0 })
    );
    // Any number of octets: the text bounds the vector.
    let long = vec!["ab"; 40].join(":");
    assert_eq!(decode_separated_vec(&long, ':'), Ok(vec![0xab; 40]));
}

/// Each kind of bad input has one outcome.
#[test]
fn each_bad_input_has_one_error() {
    let mut buffer = [0u8; 4];
    let cases: [(&str, HexError); 12] = [
        ("", HexError::Empty),
        ("abc", HexError::OddLength),
        ("+f", HexError::InvalidDigit { offset: 0 }),
        ("-f", HexError::InvalidDigit { offset: 0 }),
        ("0x0a", HexError::InvalidDigit { offset: 1 }),
        (" 0a", HexError::InvalidDigit { offset: 0 }),
        ("0a ", HexError::InvalidDigit { offset: 2 }),
        ("0a\n0", HexError::InvalidDigit { offset: 2 }),
        ("0g", HexError::InvalidDigit { offset: 1 }),
        // Two bytes, one character: refused, and nothing slices it.
        ("é", HexError::InvalidDigit { offset: 0 }),
        ("0é", HexError::InvalidDigit { offset: 1 }),
        ("0011223344", HexError::TooLong { capacity: 4 }),
    ];
    for (text, error) in cases {
        assert_eq!(decode_into(text, &mut buffer), Err(error), "{text:?}");
    }
    // The odd digit itself is checked before the length is.
    assert_eq!(
        decode_into("0a+", &mut buffer),
        Err(HexError::InvalidDigit { offset: 2 })
    );
    assert_eq!(
        decode_into("0a€", &mut buffer),
        Err(HexError::InvalidDigit { offset: 2 })
    );
    // Over-long text is refused from its length, whatever it holds.
    assert_eq!(
        decode_into("zz".repeat(5), &mut buffer),
        Err(HexError::TooLong { capacity: 4 })
    );
    assert_eq!(
        decode_into("00", &mut []),
        Err(HexError::TooLong { capacity: 0 })
    );
    assert_eq!(
        decode_array::<3>("0a0b"),
        Err(HexError::TooShort {
            expected: 3,
            found: 2
        })
    );
    assert_eq!(decode_array::<0>(""), Err(HexError::Empty));
}

#[test]
fn separated_text_has_one_separator_between_octets() {
    let mut buffer = [0u8; 6];
    assert_eq!(
        decode_separated_into("02:00:00:00:00:0b", ':', &mut buffer),
        Ok(&[2, 0, 0, 0, 0, 0x0b][..])
    );
    assert_eq!(
        decode_separated_into("aB", ':', &mut buffer),
        Ok(&[0xab][..])
    );
    let cases: [(&str, HexError); 12] = [
        ("", HexError::Empty),
        // The input `u8::from_str_radix` took as 0x0F (#2926).
        ("+f:00:00:00:00:00", HexError::InvalidDigit { offset: 0 }),
        ("00:+f:00:00:00:00", HexError::InvalidDigit { offset: 3 }),
        ("0a:", HexError::Separator { offset: 2 }),
        (":0a", HexError::InvalidDigit { offset: 0 }),
        ("0a::0b", HexError::InvalidDigit { offset: 3 }),
        ("0a-0b", HexError::Separator { offset: 2 }),
        ("0a0b", HexError::Separator { offset: 2 }),
        ("0a:b", HexError::OddLength),
        ("0a:b:0c", HexError::InvalidDigit { offset: 4 }),
        ("0a:é:", HexError::InvalidDigit { offset: 3 }),
        ("00:00:00:00:00:00:00", HexError::TooLong { capacity: 6 }),
    ];
    for (text, error) in cases {
        assert_eq!(
            decode_separated_into(text, ':', &mut buffer),
            Err(error),
            "{text:?}"
        );
    }
    assert_eq!(
        decode_separated_array::<6>("02:00:01", ':'),
        Err(HexError::TooShort {
            expected: 6,
            found: 3
        })
    );
    // A separator of more than one byte.
    assert_eq!(decode_separated_array::<2>("0a·0b", '·'), Ok([0x0a, 0x0b]));
}

/// Every error says what was wrong without quoting the text.
#[test]
fn errors_display_their_kind() {
    let shown = [
        (HexError::Empty, "no hex digits"),
        (
            HexError::TooLong { capacity: 6 },
            "more than 6 octets of hex",
        ),
        (
            HexError::InvalidDigit { offset: 3 },
            "not a hex digit at offset 3",
        ),
        (
            HexError::Separator { offset: 2 },
            "a missing or misplaced separator at offset 2",
        ),
        (HexError::OddLength, "an odd number of hex digits"),
        (
            HexError::TooShort {
                expected: 6,
                found: 3,
            },
            "3 octets of hex where 6 are needed",
        ),
    ];
    for (error, text) in shown {
        assert_eq!(error.to_string(), text);
    }
}

/// A separator for the property tests: the ones callers use, and one of
/// more than one byte.
fn separator() -> impl Strategy<Value = char> {
    prop::sample::select(vec![':', '-', ' ', '.', '·'])
}

proptest! {
    #[test]
    fn written_text_reads_back(
        octets in prop::collection::vec(any::<u8>(), 1..80),
        upper in any::<bool>(),
        separator in separator(),
    ) {
        let compact = if upper { Hex::upper(&octets) } else { Hex::lower(&octets) };
        let text = compact.to_string();
        prop_assert_eq!(&text, &reference(&octets, upper, ""));
        let mut buffer = vec![0u8; octets.len()];
        prop_assert_eq!(decode_into(&text, &mut buffer), Ok(&octets[..]));

        let separated = compact.separated(separator).to_string();
        prop_assert_eq!(&separated, &reference(&octets, upper, &separator.to_string()));
        prop_assert_eq!(
            decode_separated_into(&separated, separator, &mut buffer),
            Ok(&octets[..])
        );
        #[cfg(feature = "alloc")]
        prop_assert_eq!(decode_vec(&text), Ok(octets.clone()));
        #[cfg(feature = "alloc")]
        prop_assert_eq!(decode_separated_vec(&separated, separator), Ok(octets.clone()));
        #[cfg(feature = "alloc")]
        prop_assert_eq!(if upper { encode_upper(&octets) } else { encode(&octets) }, text);
    }

    /// Arbitrary bytes, any buffer: an outcome, never a panic, and never
    /// more octets than the buffer holds.
    #[test]
    fn arbitrary_bytes_never_panic(
        text in prop::collection::vec(any::<u8>(), 0..64),
        capacity in 0usize..40,
        separator in separator(),
    ) {
        let mut buffer = vec![0u8; capacity];
        if let Ok(octets) = decode_into(&text, &mut buffer) {
            prop_assert!(octets.len() <= capacity);
            prop_assert_eq!(octets.len() * 2, text.len());
        }
        if let Ok(octets) = decode_separated_into(&text, separator, &mut buffer) {
            prop_assert!(octets.len() <= capacity);
        }
        let _ = decode_array::<6>(&text);
        let _ = decode_separated_array::<6>(&text, separator);
        #[cfg(feature = "alloc")]
        let _ = decode_vec(&text);
        #[cfg(feature = "alloc")]
        let _ = decode_separated_vec(&text, separator);
    }

    /// Arbitrary text, multi-byte characters included.
    #[test]
    fn arbitrary_text_never_panics(text in "\\PC{0,40}", separator in separator()) {
        let mut buffer = [0u8; 18];
        let _ = decode_into(&text, &mut buffer);
        let _ = decode_separated_into(&text, separator, &mut buffer);
        let _ = decode_array::<16>(&text);
        let _ = decode_separated_array::<6>(&text, separator);
    }

    /// One pair decodes exactly when both bytes are hex digits: where
    /// `u8::from_str_radix` also takes a sign, the codec doesn't.
    #[test]
    fn a_pair_is_two_digits(high in any::<u8>(), low in any::<u8>()) {
        let pair = [high, low];
        let digits = high.is_ascii_hexdigit() && low.is_ascii_hexdigit();
        let decoded = decode_array::<1>(pair);
        prop_assert_eq!(decoded.is_ok(), digits);
        if let (Ok([octet]), Ok(text)) = (decoded, core::str::from_utf8(&pair)) {
            prop_assert_eq!(Ok(octet), u8::from_str_radix(text, 16));
        }
    }
}
