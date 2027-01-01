//! A ledger value's octets as the files keep them: hex (#2926).

use super::*;

fn read(bytes: &str) -> Result<Stored, serde_json::Error> {
    serde_json::from_str(&format!(r#"{{"bytes":"{bytes}","text":"x"}}"#))
}

/// The octets go out as lowercase hex and come back from either case.
#[test]
fn stored_octets_round_trip_as_hex() {
    let stored = Stored {
        bytes: vec![0x44, 0x42, 0x90, 0x00, 0xAB],
        text: "x".into(),
    };
    let json = serde_json::to_string(&stored).unwrap();
    assert_eq!(json, r#"{"bytes":"44429000ab","text":"x"}"#);
    assert_eq!(serde_json::from_str::<Stored>(&json).unwrap(), stored);
    assert_eq!(read("44429000AB").unwrap(), stored);
    assert_eq!(read("").unwrap().bytes, Vec::<u8>::new());
}

/// Two digits an octet and nothing else: `u8::from_str_radix` read `+f`
/// as 0x0F before #2926, and a multi-byte character must not split.
#[test]
fn stored_octets_refuse_anything_but_digit_pairs() {
    for bad in [
        "+f", "44+f", "-1", "4", " 44", "44 ", "0x44", "é4", "4é", "zz",
    ] {
        assert!(read(bad).is_err(), "{bad}");
    }
}
