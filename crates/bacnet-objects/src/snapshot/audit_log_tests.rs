//! The Audit Log slot (#2047): its round trip without std, the kinds it
//! refuses with, the legacy schemas, the two-slot choice [`audit_log::newest`]
//! makes, and the octets the file backend writes.

use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult,
};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;

use super::tests::{DATE, at, oid, reseal};
use super::{PersistenceErrorKind, audit_log, journal};
use crate::audit::persistence::codec::{SCHEMA_VERSION_V1, SCHEMA_VERSION_V2, encode_for_version};
use crate::audit::{
    AuditLogSnapshot, CompletedAuditReceipt, MAX_AUDIT_RECEIPT_KEY_BYTES, MAX_AUDIT_RECORDS,
};
use crate::durable::crc32;

fn object() -> ObjectIdentifier {
    oid(ObjectType::AUDIT_LOG, 2)
}

fn record(sequence_number: u64, datum: BACnetAuditLogDatum) -> BACnetAuditLogRecordResult {
    BACnetAuditLogRecordResult {
        sequence_number,
        record: BACnetAuditLogRecord {
            timestamp: (DATE, at(8)),
            datum,
        },
    }
}

fn snapshot(generation: u64) -> AuditLogSnapshot {
    AuditLogSnapshot {
        object_identifier: object(),
        generation,
        capacity: 4,
        log_enable: true,
        total_record_count: 7,
        records: vec![
            record(
                6,
                BACnetAuditLogDatum::LogStatus(LogStatus::LOG_INTERRUPTED),
            ),
            record(7, BACnetAuditLogDatum::TimeChange(2.5)),
        ],
        completed_receipts: vec![CompletedAuditReceipt::new(vec![4, 5], 9_000).unwrap()],
        description: None,
    }
}

fn slot(generation: u64) -> Vec<u8> {
    audit_log::encode(&snapshot(generation)).unwrap()
}

#[test]
fn a_snapshot_round_trips_in_version_3() {
    let octets = slot(3);
    assert_eq!(octets[..8], audit_log::MAGIC);
    assert_eq!(octets[8..10], audit_log::VERSION.to_be_bytes());
    assert_eq!(audit_log::decode(object(), &octets), Ok(snapshot(3)));
}

/// Versions 1 and 2 still load. Their log-status records were stored with
/// the bits reversed, so a version 2 slot of today's octets reads back
/// with them reversed, and saves again as version 3.
#[test]
fn versions_1_and_2_still_load() {
    let mut without_receipts = snapshot(3);
    without_receipts.completed_receipts.clear();
    without_receipts.records[0].record.datum = BACnetAuditLogDatum::TimeChange(1.0);
    let v1 = encode_for_version(&without_receipts, SCHEMA_VERSION_V1).unwrap();
    assert_eq!(audit_log::decode(object(), &v1), Ok(without_receipts));

    let v2 = encode_for_version(&snapshot(3), SCHEMA_VERSION_V2).unwrap();
    let loaded = audit_log::decode(object(), &v2).unwrap();
    let BACnetAuditLogDatum::LogStatus(status) = loaded.records[0].record.datum else {
        panic!("a log-status record");
    };
    assert_eq!(status, LogStatus::LOG_DISABLED);
    assert_eq!(audit_log::encode(&loaded).unwrap()[8..10], [0, 3]);
}

#[test]
fn a_slot_refuses_with_the_kind_it_names() {
    let octets = slot(3);
    let kind = |octets: &[u8], object| {
        let error = audit_log::decode(object, octets).unwrap_err();
        (error.kind(), error.is_damage())
    };
    let truncated = (PersistenceErrorKind::Truncated, true);
    assert_eq!(kind(&octets[..octets.len() - 1], object()), truncated);
    assert_eq!(kind(&octets[..20], object()), truncated);
    // An erased length field reads as cut short, never as an overflow.
    let mut erased = octets.clone();
    erased[22..26].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(kind(&erased, object()), truncated);
    let mut flipped = octets.clone();
    flipped[30] ^= 1;
    assert_eq!(
        kind(&flipped, object()),
        (PersistenceErrorKind::Damaged, true)
    );
    let mut newer = octets.clone();
    newer[8..10].copy_from_slice(&6u16.to_be_bytes());
    reseal(&mut newer);
    assert_eq!(
        kind(&newer, object()),
        (PersistenceErrorKind::UnknownVersion(6), false)
    );
    let other = oid(ObjectType::AUDIT_LOG, 3);
    assert_eq!(
        kind(&octets, other),
        (PersistenceErrorKind::OtherObject, false)
    );
    // A capacity past the cap, sealed: damage, not a refusal to save.
    let mut capacity = octets.clone();
    capacity[26..30].copy_from_slice(&(MAX_AUDIT_RECORDS + 1).to_be_bytes());
    reseal(&mut capacity);
    assert_eq!(
        kind(&capacity, object()),
        (PersistenceErrorKind::Damaged, true)
    );
    let mut huge = octets;
    huge.resize(audit_log::MAX_LEN + 1, 0);
    assert_eq!(
        kind(&huge, object()),
        (PersistenceErrorKind::TooLarge, true)
    );
}

#[test]
fn a_snapshot_that_does_not_hold_together_never_encodes() {
    let mut zero = snapshot(3);
    zero.generation = 0;
    // Record numbers rise, and never pass Total_Record_Count.
    let mut falling = snapshot(3);
    falling.records[0].sequence_number = 7;
    let mut ahead = snapshot(3);
    ahead.total_record_count = 6;
    for refused in [zero, falling, ahead] {
        // As version 5 too, whose numbers may skip but hold to the rest.
        for octets in [
            audit_log::encode(&refused),
            audit_log::encode_journaled(&refused),
        ] {
            let error = octets.unwrap_err();
            assert_eq!(error.kind(), PersistenceErrorKind::RefusedOnEncode);
            assert!(!error.is_damage());
        }
    }
}

#[test]
fn the_newer_slot_wins_and_damage_is_passed_over() {
    let newest = |slots| audit_log::newest(object(), slots);
    assert_eq!(newest([None, None]), Ok(None));
    let (three, four) = (slot(3), slot(4));
    let chosen = newest([Some(&four), Some(&three)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.generation), (0, 4));
    let cut = &four[..four.len() - 1];
    let chosen = newest([Some(cut), Some(&three)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.generation), (1, 3));
    assert!(
        chosen.passed_over[0]
            .as_ref()
            .is_some_and(|error| error.is_damage())
    );
    // Nothing sound: the damage, not an empty store.
    for slots in [[Some(cut), None], [Some(cut), Some(cut)]] {
        assert_eq!(
            newest(slots).unwrap_err().kind(),
            PersistenceErrorKind::Truncated
        );
    }
    // A sound slot this build must not take stops the choice.
    let mut newer = slot(5);
    newer[8..10].copy_from_slice(&6u16.to_be_bytes());
    reseal(&mut newer);
    assert!(newest([Some(&three), Some(&newer)]).is_err());
}

/// One generation twice is one snapshot when both encode to the same
/// version 3 octets, whatever version each slot was saved in.
#[test]
fn one_generation_twice_is_compared_as_version_3() {
    let newest = |slots| audit_log::newest(object(), slots);
    let three = slot(3);
    let mut legacy = snapshot(3);
    legacy.records[0].record.datum = BACnetAuditLogDatum::TimeChange(1.0);
    let v2 = encode_for_version(&legacy, SCHEMA_VERSION_V2).unwrap();
    let v3 = audit_log::encode(&legacy).unwrap();
    assert_ne!(v2, v3);
    let chosen = newest([Some(&v3), Some(&v2)]).unwrap().unwrap();
    assert_eq!((chosen.slot, chosen.snapshot), (0, legacy));
    let error = newest([Some(&three), Some(&v3)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
    assert!(error.to_string().contains("one generation"), "{error}");
}

/// A receipt key at its cap round-trips; a slot whose key runs one octet
/// past it is damage.
#[test]
fn a_receipt_key_at_the_cap_loads_and_one_past_it_does_not() {
    let mut at_cap = snapshot(3);
    at_cap.completed_receipts =
        vec![CompletedAuditReceipt::new(vec![0xAB; MAX_AUDIT_RECEIPT_KEY_BYTES], 1).unwrap()];
    let octets = audit_log::encode(&at_cap).unwrap();
    assert_eq!(audit_log::decode(object(), &octets), Ok(at_cap));

    // The key's length field sits before the key and the checksum.
    let mut past = octets;
    let at = past.len() - 4 - MAX_AUDIT_RECEIPT_KEY_BYTES - 4;
    past[at..at + 4].copy_from_slice(&(MAX_AUDIT_RECEIPT_KEY_BYTES as u32 + 1).to_be_bytes());
    past.insert(past.len() - 4, 0xAB);
    let payload = (past.len() - 26 - 4) as u32;
    past[22..26].copy_from_slice(&payload.to_be_bytes());
    let end = past.len() - 4;
    let checksum = crc32(&past[..end]);
    past[end..].copy_from_slice(&checksum.to_be_bytes());
    let error = audit_log::decode(object(), &past).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
}

/// A tie compares octets, not values: a NaN record matches itself, and
/// -0.0 differs from +0.0, as the file backend has always decided.
#[test]
fn a_tie_compares_octets_not_values() {
    let newest = |slots| audit_log::newest(object(), slots);
    let with = |value: f32| {
        let mut snapshot = snapshot(3);
        snapshot.records[1].record.datum = BACnetAuditLogDatum::TimeChange(value);
        audit_log::encode(&snapshot).unwrap()
    };
    let nan = with(f32::NAN);
    let chosen = newest([Some(&nan), Some(&nan)]).unwrap().unwrap();
    assert_eq!(chosen.slot, 0);
    let (negative, positive) = (with(-0.0), with(0.0));
    let error = newest([Some(&negative), Some(&positive)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);

    // A start reads version 5 slots, beside a journal, and decides a tie
    // the same way.
    let journaled = |value: f32| {
        let mut snapshot = snapshot(3);
        snapshot.records[1].record.datum = BACnetAuditLogDatum::TimeChange(value);
        audit_log::encode_journaled(&snapshot).unwrap()
    };
    let start = |slots| audit_log::recover(object(), slots, &[]);
    let nan = journaled(f32::NAN);
    assert!(start([Some(&nan), Some(&nan)]).unwrap().snapshot.is_some());
    let (negative, positive) = (journaled(-0.0), journaled(0.0));
    let error = start([Some(&negative), Some(&positive)]).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
}

/// Version 5 (#2921) is the image of a log with a journal: it holds the
/// written Description or says there is none, and a build that reads
/// only up to version 4 refuses it by its version.
#[test]
fn version_5_round_trips_with_and_without_a_description() {
    for description in [None, Some("north plant"), Some("")] {
        let mut held = snapshot(3);
        held.description = description.map(String::from);
        let octets = audit_log::encode_journaled(&held).unwrap();
        assert_eq!(octets[8..10], audit_log::VERSION_JOURNALED.to_be_bytes());
        assert_eq!(audit_log::decode(object(), &octets), Ok(held));
    }
    // The flag is one octet, 0 or 1.
    let octets = audit_log::encode_journaled(&snapshot(3)).unwrap();
    let mut other = octets.clone();
    let flag = other.len() - 5;
    assert_eq!(other[flag], 0);
    other[flag] = 2;
    reseal(&mut other);
    let error = audit_log::decode(object(), &other).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
}

/// A log that skipped record numbers (its journal was damaged, or its
/// storage failed under a record) holds records whose numbers rise by
/// more than one, and counts past its newest record.
#[test]
fn record_numbers_may_skip_but_never_fall() {
    let mut skipped = snapshot(3);
    skipped.records[0].sequence_number = 2;
    skipped.total_record_count = 40;
    let octets = audit_log::encode_journaled(&skipped).unwrap();
    assert_eq!(audit_log::decode(object(), &octets), Ok(skipped.clone()));
    // Only as version 5: below it the numbers are consecutive and end at
    // the count, as every build that reads those versions requires, so
    // `encode` writes no such image and `decode` reads none.
    assert_eq!(
        audit_log::encode(&skipped).unwrap_err().kind(),
        PersistenceErrorKind::RefusedOnEncode
    );
    let mut older = octets;
    older[8..10].copy_from_slice(&3u16.to_be_bytes());
    older.truncate(older.len() - 5);
    older.extend_from_slice(&[0; 4]);
    let payload = (older.len() - 26 - 4) as u32;
    older[22..26].copy_from_slice(&payload.to_be_bytes());
    reseal(&mut older);
    assert_eq!(
        audit_log::decode(object(), &older).unwrap_err().kind(),
        PersistenceErrorKind::Damaged
    );
    // The same octets with consecutive numbers are a version 3 image.
    let whole = audit_log::encode(&snapshot(3)).unwrap();
    assert_eq!(audit_log::decode(object(), &whole), Ok(snapshot(3)));
    // Round the end of the cycle, where 1 follows 2^64 - 1.
    let mut wrapped = snapshot(3);
    wrapped.records[0].sequence_number = u64::MAX - 1;
    wrapped.records[1].sequence_number = 2;
    wrapped.total_record_count = 2;
    assert!(audit_log::encode_journaled(&wrapped).is_ok());
    let mut repeated = snapshot(3);
    repeated.records[0].sequence_number = 7;
    assert!(audit_log::encode_journaled(&repeated).is_err());
}

/// `snapshot(generation)` with a written Description, as version 4.
fn described(generation: u64) -> (AuditLogSnapshot, Vec<u8>) {
    let mut held = snapshot(generation);
    held.description = Some("north plant".into());
    let octets = audit_log::encode(&held).unwrap();
    assert_eq!(octets[8..10], [0, 4]);
    (held, octets)
}

fn journaled(generation: u64) -> Vec<u8> {
    audit_log::encode_journaled(&snapshot(generation)).unwrap()
}

/// `octets` with one payload octet changed, so that the checksum fails.
fn flipped(mut octets: Vec<u8>) -> Vec<u8> {
    octets[30] ^= 1;
    octets
}

/// A sound version 5 image is whole only with its journal (#3258): it
/// stops the choice in either slot, whatever the other one holds.
#[test]
fn newest_refuses_a_journaled_image_in_either_slot() {
    let image = journaled(3);
    let mut others = vec![
        ("nothing", None),
        ("damaged version 4", Some(flipped(described(4).1))),
        ("damaged version 5", Some(flipped(journaled(4)))),
        ("sound version 5", Some(journaled(4))),
    ];
    // The version 5 image is the newer, of the same generation, the older.
    for generation in [2, 3, 4] {
        others.push(("version 3", Some(slot(generation))));
        others.push(("version 4", Some(described(generation).1)));
    }
    for (what, other) in &others {
        let other = other.as_deref();
        for slots in [[Some(&image[..]), other], [other, Some(&image[..])]] {
            let error = audit_log::newest(object(), slots).unwrap_err();
            assert_eq!(
                error.kind(),
                PersistenceErrorKind::UnknownVersion(5),
                "{what}"
            );
            assert!(!error.is_damage(), "{what}");
        }
    }
}

/// The version is judged once the checksum holds, before the object and
/// the payload, as 0.16 judges it.
#[test]
fn newest_judges_a_journaled_image_by_its_version_first() {
    let refusal = |object, image: &[u8]| {
        audit_log::newest(object, [Some(image), None])
            .unwrap_err()
            .kind()
    };
    let unknown = PersistenceErrorKind::UnknownVersion(5);
    let image = journaled(3);
    assert_eq!(refusal(oid(ObjectType::AUDIT_LOG, 3), &image), unknown);
    // A Description flag no save writes, sealed.
    let mut contents = image;
    let flag = contents.len() - 5;
    contents[flag] = 2;
    reseal(&mut contents);
    assert_eq!(refusal(object(), &contents), unknown);
}

/// A version 5 image whose checksum fails is damage, passed over for a
/// sound image of an older version, whichever is newer.
#[test]
fn newest_passes_over_a_damaged_journaled_image() {
    let (held, whole) = described(3);
    for generation in [2, 4] {
        let damaged = flipped(journaled(generation));
        for at in [0, 1] {
            let mut slots = [Some(&whole[..]); 2];
            slots[at] = Some(&damaged[..]);
            let chosen = audit_log::newest(object(), slots).unwrap().unwrap();
            assert_eq!((chosen.slot, &chosen.snapshot), (1 - at, &held));
            let passed = chosen.passed_over[at].as_ref().unwrap();
            assert_eq!(passed.kind(), PersistenceErrorKind::Damaged);
            assert_eq!(chosen.passed_over[1 - at], None);
        }
    }
    // Nothing sound beside it: the last slot's damage.
    let damaged = flipped(journaled(4));
    let cut = &whole[..whole.len() - 1];
    for (slots, kind) in [
        ([Some(&damaged[..]), None], PersistenceErrorKind::Damaged),
        ([Some(cut), Some(&damaged)], PersistenceErrorKind::Damaged),
        ([Some(&damaged), Some(cut)], PersistenceErrorKind::Truncated),
    ] {
        let error = audit_log::newest(object(), slots).unwrap_err();
        assert_eq!(error.kind(), kind);
    }
}

#[test]
fn newest_loads_versions_1_to_4_from_either_slot() {
    for version in audit_log::OLDEST_VERSION..=audit_log::VERSION_WITH_DESCRIPTION {
        let mut held = snapshot(3);
        // Versions 1 and 2 hold log-status bits reversed.
        held.records[0].record.datum = BACnetAuditLogDatum::TimeChange(1.0);
        if version == SCHEMA_VERSION_V1 {
            held.completed_receipts.clear();
        }
        if version == audit_log::VERSION_WITH_DESCRIPTION {
            held.description = Some("north plant".into());
        }
        let octets = encode_for_version(&held, version).unwrap();
        for (at, slots) in [[Some(&octets[..]), None], [None, Some(&octets[..])]]
            .into_iter()
            .enumerate()
        {
            let chosen = audit_log::newest(object(), slots).unwrap().unwrap();
            assert_eq!((chosen.slot, &chosen.snapshot), (at, &held), "{version}");
            assert_eq!(chosen.passed_over, [None, None]);
        }
    }
}

/// What `newest` refuses, `recover` reads with its journal.
#[test]
fn recover_still_reads_a_journaled_image() {
    let held = snapshot(3);
    let image = journaled(3);
    let mut octets = journal::header(object()).to_vec();
    let mark = journal::Mark {
        generation: held.generation,
        total_record_count: held.total_record_count,
    };
    octets.extend_from_slice(&mark.encode().unwrap());
    let older = described(2).1;
    for slots in [
        [Some(&image[..]), Some(&older[..])],
        [Some(&older[..]), Some(&image[..])],
    ] {
        assert!(audit_log::newest(object(), slots).is_err());
        let recovered = audit_log::recover(object(), slots, &octets).unwrap();
        assert!(!recovered.damaged);
        assert_eq!(recovered.snapshot.as_ref(), Some(&held));
    }
}
