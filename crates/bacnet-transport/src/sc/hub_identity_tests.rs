use super::*;

fn pin(byte: u8) -> ScKeyPin {
    ScKeyPin::from_sha256([byte; 32])
}

#[test]
fn the_name_check_reads_and_prints_its_two_names() {
    assert_eq!(ScHubNameCheck::default(), ScHubNameCheck::Required);
    for check in ScHubNameCheck::ALL.iter().copied() {
        assert_eq!(check.as_str().parse::<ScHubNameCheck>(), Ok(check));
        assert_eq!(check.to_string(), check.as_str());
    }
    assert_eq!(ScHubNameCheck::Off.as_str(), "off");
    for text in ["", "Off", "OFF", "none", "required ", "on"] {
        assert_eq!(
            text.parse::<ScHubNameCheck>(),
            Err(ScHubNameCheckParseError),
            "{text:?}"
        );
    }
    assert_eq!(
        ScHubNameCheckParseError.to_string(),
        "unknown hub name check: expected required or off"
    );
}

#[test]
fn a_pin_is_the_prefix_and_64_hex_digits() {
    let digest: [u8; 32] = std::array::from_fn(|i| (i * 7) as u8);
    let pin = ScKeyPin::from_sha256(digest);
    let text = pin.to_string();
    assert!(text.starts_with("spki-sha256:"), "{text}");
    assert_eq!(text.len(), 12 + 64);
    assert_eq!(text, text.to_lowercase());
    assert_eq!(text.parse::<ScKeyPin>(), Ok(pin));
    assert_eq!(pin.sha256(), &digest);
    // Hex digits in either case; the prefix exactly.
    let upper = format!("spki-sha256:{}", text[12..].to_uppercase());
    assert_eq!(upper.parse::<ScKeyPin>(), Ok(pin));
    assert_eq!(format!("{pin:?}"), format!("ScKeyPin({text})"));

    let digits = "0".repeat(64);
    for bad in [
        String::new(),
        digits.clone(),
        format!("SPKI-SHA256:{digits}"),
        format!("sha256:{digits}"),
        format!("spki-sha256:{}", "0".repeat(63)),
        format!("spki-sha256:{}", "0".repeat(65)),
        format!("spki-sha256:{}g", "0".repeat(63)),
        format!("spki-sha256: {}", "0".repeat(63)),
        // A sign that `from_str_radix` would take.
        format!("spki-sha256:+0{}", "0".repeat(62)),
        format!("spki-sha256:{}é", "0".repeat(62)),
    ] {
        assert_eq!(bad.parse::<ScKeyPin>(), Err(ScKeyPinParseError), "{bad:?}");
    }
    assert_eq!(
        ScKeyPinParseError.to_string(),
        "a BACnet/SC key pin is spki-sha256: followed by 64 hex digits"
    );
}

#[test]
fn pins_are_at_most_eight_and_never_repeated() {
    assert!(ScHubKeyPins::default().is_empty());
    assert_eq!(ScHubKeyPins::new([]).unwrap(), ScHubKeyPins::default());
    let eight = ScHubKeyPins::new((0..8).map(pin)).unwrap();
    assert_eq!(eight.len(), ScHubKeyPins::MAX);
    assert!(eight.contains(&pin(7)));
    assert!(!eight.contains(&pin(8)));
    assert_eq!(eight.as_slice()[0], pin(0));

    let Err(Error::InvalidConfig(refusal)) = ScHubKeyPins::new((0..9).map(pin)) else {
        panic!("a ninth pin was taken");
    };
    assert_eq!(
        refusal.to_string(),
        "a BACnet/SC node takes at most 8 hub key pins; more were given"
    );
    // A pin given twice is refused, naming it, even beside other pins.
    let Err(Error::InvalidConfig(refusal)) = ScHubKeyPins::new([pin(1), pin(2), pin(1)]) else {
        panic!("a repeated pin was taken");
    };
    assert_eq!(
        refusal.to_string(),
        format!("the BACnet/SC hub key pin {} is given twice", pin(1))
    );
}

#[test]
fn a_hub_check_declares_the_setting_and_a_count() {
    assert_eq!(
        ScHubCheck::default(),
        ScHubCheck::new(ScHubNameCheck::Required, &ScHubKeyPins::default())
    );
    let two = ScHubKeyPins::new([pin(1), pin(2)]).unwrap();
    let off = ScHubCheck::new(ScHubNameCheck::Off, &two);
    assert_eq!(off.name_check(), ScHubNameCheck::Off);
    assert_eq!(off.key_pins(), 2);
    // The count comes from a pin set, so it never passes the most a node
    // takes.
    let most = ScHubKeyPins::new((1..=8).map(pin)).unwrap();
    let full = ScHubCheck::new(ScHubNameCheck::Required, &most);
    assert_eq!(full.key_pins(), ScHubKeyPins::MAX);
}
