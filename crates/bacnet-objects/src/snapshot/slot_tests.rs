//! A log slot's length checks, and the two-slot choice [`log::newest`]
//! makes for the file backend and any other.

use bacnet_types::constructed::{BACnetLogRecord, LogDatum};

use super::tests::{reseal, trend};
use super::{PersistenceErrorKind, log};

fn slot(generation: u64) -> Vec<u8> {
    let mut snapshot = trend();
    snapshot.generation = generation;
    log::encode(&snapshot).unwrap()
}

/// `slot` with its declared payload length set to `length`.
fn declaring(length: u32) -> Vec<u8> {
    let mut octets = slot(3);
    octets[22..26].copy_from_slice(&length.to_be_bytes());
    reseal(&mut octets);
    octets
}

/// Erased flash reads as all ones: a length field near `u32::MAX` must be
/// refused as cut short, never overflow (a 32-bit `usize` would).
#[test]
fn a_huge_declared_length_is_truncation_not_a_panic() {
    let object = trend().object_identifier;
    for length in [u32::MAX, 0xFFFF_FFE2, 0xFFFF_FFE1, u32::MAX / 2] {
        let error = log::decode::<BACnetLogRecord>(object, &declaring(length)).unwrap_err();
        assert_eq!(error.kind(), PersistenceErrorKind::Truncated, "{length:#x}");
    }
    let erased = vec![0xFF; slot(3).len()];
    let error = log::decode::<BACnetLogRecord>(object, &erased).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::NotThisFormat);
}

#[test]
fn a_slot_past_the_cap_is_too_large() {
    let mut octets = slot(3);
    // Zeroed pages: nothing is touched before the length is refused.
    octets.resize(log::MAX_LEN + 1, 0);
    let error = log::decode::<BACnetLogRecord>(trend().object_identifier, &octets).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::TooLarge);
    assert!(error.is_damage());
}

fn newest(
    slots: [Option<&[u8]>; 2],
) -> Result<Option<log::NewestSlot<BACnetLogRecord>>, super::PersistenceError> {
    log::newest(trend().object_identifier, slots)
}

#[test]
fn the_newer_sound_slot_wins_and_damage_is_passed_over() {
    assert_eq!(newest([None, None]), Ok(None));
    let (three, four) = (slot(3), slot(4));
    let chosen = newest([Some(&three), Some(&four)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.generation), (1, 4));
    assert_eq!(chosen.snapshot.generation, 4);
    assert_eq!(chosen.passed_over, [None, None]);

    let cut = &four[..four.len() - 1];
    let chosen = newest([Some(&three), Some(cut)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.generation), (0, 3));
    assert_eq!(
        chosen.passed_over[1].as_ref().map(|error| error.kind()),
        Some(PersistenceErrorKind::Truncated)
    );
}

/// With no slot to load, damage is an error, not an empty store.
#[test]
fn damage_with_nothing_sound_is_an_error() {
    let four = slot(4);
    let cut = &four[..four.len() - 1];
    for slots in [[Some(cut), None], [None, Some(cut)], [Some(cut), Some(cut)]] {
        let error = newest(slots).unwrap_err();
        assert_eq!(error.kind(), PersistenceErrorKind::Truncated);
    }
}

#[test]
fn one_generation_twice_must_hold_one_snapshot() {
    let three = slot(3);
    let chosen = newest([Some(&three), Some(&three)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.generation), (0, 3));

    let mut other = trend();
    other.generation = 3;
    other.notification_threshold += 1;
    let other = log::encode(&other).unwrap();
    let error = newest([Some(&three), Some(&other)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
    assert!(error.to_string().contains("one generation"), "{error}");
}

/// A sound slot this build must not take stops the load: no falling back
/// to the older slot.
#[test]
fn a_refused_slot_stops_the_choice() {
    let mut newer = slot(4);
    newer[8..10].copy_from_slice(&9u16.to_be_bytes());
    reseal(&mut newer);
    let three = slot(3);
    let error = newest([Some(&three), Some(&newer)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::UnknownVersion(9));
}

/// A tie compares octets, not values, in the two-slot choice and in the
/// start's read alike: a record holding a NaN matches itself, and -0.0
/// differs from +0.0, as an Audit Log's tie is decided.
#[test]
fn a_tie_compares_octets_not_values() {
    let with = |value: f32| {
        let mut snapshot = trend();
        snapshot.generation = 3;
        snapshot.records[1].log_datum = LogDatum::RealValue(value);
        log::encode(&snapshot).unwrap()
    };
    let start = |slots: [Option<&[u8]>; 2]| {
        log::recover::<BACnetLogRecord>(trend().object_identifier, slots, &[])
    };
    let nan = with(f32::NAN);
    assert_eq!(newest([Some(&nan), Some(&nan)]).unwrap().unwrap().slot, 0);
    assert!(start([Some(&nan), Some(&nan)]).unwrap().snapshot.is_some());
    let (negative, positive) = (with(-0.0), with(0.0));
    let error = newest([Some(&negative), Some(&positive)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
    let error = start([Some(&negative), Some(&positive)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
}

/// Of a tie, an image that decodes but does not encode is damage: its
/// slot is passed over for the other, as a slot that does not decode is,
/// and the start goes on rather than failing on the encode error.
#[test]
fn a_tied_image_that_does_not_encode_is_damage() {
    let refused = || {
        Err(super::refused_on_encode(
            "holds a value the format can't keep",
        ))
    };
    let format = "log snapshot";
    let three = slot(3);
    assert_eq!(
        super::tie(Ok(three.clone()), Ok(three.clone()), format),
        Ok([None, None])
    );
    let [held, found] = super::tie(refused(), Ok(three.clone()), format).unwrap();
    assert_eq!(
        held.map(|error| error.kind()),
        Some(PersistenceErrorKind::Damaged)
    );
    assert!(found.is_none());
    let [held, found] = super::tie(Ok(three.clone()), refused(), format).unwrap();
    assert!(held.is_none());
    assert_eq!(
        found.map(|error| error.kind()),
        Some(PersistenceErrorKind::Damaged)
    );
    let both = super::tie(refused(), refused(), format).unwrap();
    assert!(
        both.iter()
            .all(|error| error.as_ref().is_some_and(|error| error.is_damage()))
    );
    let error = super::tie(Ok(three), Ok(slot(4)), format).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
}
