//! The password compare (#2915): equal only for the same octets and the
//! same length, padding or not.

use super::*;

#[test]
fn equal_passwords_match() {
    assert!(password_matches("reinit-pw", "reinit-pw"));
    assert!(password_matches("x", "x"));
    // Twenty four-octet characters fill the buffer exactly.
    let widest = "\u{1F512}".repeat(MAX_PASSWORD_CHARS);
    assert_eq!(widest.len(), PASSWORD_ROOM);
    assert!(password_matches(&widest, &widest));
}

#[test]
fn differing_passwords_do_not_match() {
    for (supplied, expected) in [
        ("reinit-pw", "reinit-px"),
        ("reinit-p", "reinit-pw"),
        ("reinit-pw", "reinit-p"),
        ("", "pw"),
        ("pw", ""),
        ("Reinit-pw", "reinit-pw"),
    ] {
        assert!(
            !password_matches(supplied, expected),
            "{supplied:?} matched {expected:?}"
        );
    }
}

/// The padding is zeros, so a password that ends in NUL characters pads to
/// the same buffer as the one without them: only the length tells them
/// apart.
#[test]
fn trailing_nul_characters_differ_by_length_alone() {
    assert!(!password_matches("pw\0", "pw"));
    assert!(!password_matches("pw", "pw\0\0"));
    assert!(password_matches("pw\0", "pw\0"));
}

/// More octets than the buffer holds never match, not even themselves;
/// neither the decoder nor the configuration passes such a password on.
#[test]
fn a_password_past_the_room_never_matches() {
    let long = "a".repeat(PASSWORD_ROOM + 1);
    assert!(!password_matches(&long, &long));
    assert!(!password_matches(&long, "a"));
    assert!(!password_matches("a", &long));
}
