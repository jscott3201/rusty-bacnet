//! The seed inputs in `seeds/log_journal_restore/`: journals built with
//! the codec, each laid out as the target's input. [`seeds_are_saved`]
//! holds the files to what this module builds (`SEEDS_WRITE=1 cargo test`
//! writes them again), and [`every_seed_passes`] replays every file there,
//! so a minimized failing input saved beside them stays a regression test.

use std::fs;
use std::path::{Path, PathBuf};

use bacnet_objects::snapshot::journal::{
    Entry, LogState, MARK_OFFSET, Mark, SequenceCycle, TRANSACTIONS_OFFSET, TransactionBuilder,
    new_journal,
};

use super::{
    IMAGE, NEAR_END, REFUSE, SEAL_HEADER, SEAL_MARK, SEAL_TRANSACTIONS, SETUP_LEN, WIDE, check,
    object,
};

fn directory() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("seeds")
        .join("log_journal_restore")
}

fn append(sequence_number: u64) -> Entry<'static> {
    Entry::Append {
        sequence_number,
        record: &[0x0e, 0x0f],
    }
}

fn transaction(number: u64, entries: &[Entry<'_>]) -> Vec<u8> {
    let mut builder = TransactionBuilder::new(number);
    for entry in entries {
        builder.push(entry).unwrap();
    }
    builder.finish().unwrap()
}

/// The setup octets for an image of `generation` holding `held` of
/// `buffer_size` records, its count given by octet `count`.
fn setup(flags: u8, generation: u8, count: u8, buffer_size: u8, held: u8) -> Vec<u8> {
    vec![flags | IMAGE, generation, count, buffer_size, held, 1]
}

/// A journal under the mark `(generation, count)`, or a zero mark.
fn journal(mark: Option<(u64, u64)>, transactions: &[Vec<u8>]) -> Vec<u8> {
    let mut journal = new_journal(object()).to_vec();
    if let Some((generation, total_record_count)) = mark {
        let mark = Mark {
            generation,
            total_record_count,
        };
        journal[MARK_OFFSET..].copy_from_slice(&mark.encode().unwrap());
    }
    for transaction in transactions {
        journal.extend_from_slice(transaction);
    }
    journal
}

/// Three transactions after image 4 (count 10): records, a purge with its
/// record and state, and settings.
fn three() -> Vec<Vec<u8>> {
    vec![
        transaction(5, &[append(11), append(12)]),
        transaction(
            6,
            &[
                Entry::Purge,
                append(13),
                Entry::State(LogState {
                    buffer_size: 4,
                    log_enable: true,
                    stop_when_full: true,
                    total_record_count: 13,
                    last_notify_record: 12,
                    records_since_notification_from: 12,
                    notification_threshold: 2,
                }),
            ],
        ),
        transaction(7, &[Entry::Settings(&[1, 2, 3])]),
    ]
}

/// An Audit Log's batch round the end of `cycle`: records, a merge into a
/// stored one and a receipt.
fn round_the_end(cycle: SequenceCycle) -> Vec<Vec<u8>> {
    let last = cycle.last();
    vec![
        transaction(
            3,
            &[
                append(last - 1),
                append(last),
                append(1),
                Entry::Replace {
                    sequence_number: last,
                    record: &[0x2a],
                },
                Entry::Receipt {
                    completed_at_unix_millis: 1_700_000_000_000,
                    key: b"request",
                },
            ],
        ),
        transaction(4, &[append(2)]),
    ]
}

fn generated() -> Vec<(&'static str, Vec<u8>)> {
    let image = || setup(0, 4, 10, 4, 3);
    let with = |mut setup: Vec<u8>, journal: &[u8]| {
        assert_eq!(setup.len(), SETUP_LEN);
        setup.extend_from_slice(journal);
        setup
    };
    let sound = journal(Some((4, 10)), &three());
    let mut seeds = vec![
        ("sound", with(image(), &sound)),
        (
            "first-open",
            with(setup(0, 1, 0, 4, 0), &journal(None, &[])),
        ),
        ("emptied", with(image(), &journal(Some((4, 10)), &[]))),
        ("folded", with(setup(0, 6, 13, 4, 1), &sound)),
        ("refused", with(setup(REFUSE, 4, 10, 4, 3), &sound)),
        ("no-image", {
            let mut input = with(image(), &sound);
            input[0] &= !IMAGE;
            input
        }),
        ("erased", with(image(), &[0xff; 64])),
        (
            "mark-ahead",
            with(image(), &journal(Some((9, 23)), &three())),
        ),
    ];
    let mut torn = sound.clone();
    torn.truncate(sound.len() - 3);
    seeds.push(("torn-tail", with(image(), &torn)));
    let mut zero_tail = sound.clone();
    zero_tail.extend_from_slice(&[0; 40]);
    seeds.push(("zero-tail", with(image(), &zero_tail)));
    let mut erased_tail = sound.clone();
    erased_tail.extend_from_slice(&[0xff; 40]);
    seeds.push(("erased-tail", with(image(), &erased_tail)));
    let middle = TRANSACTIONS_OFFSET + three()[0].len();
    let mut flipped_length = sound.clone();
    flipped_length[middle + 3] ^= 0x40;
    seeds.push(("flipped-length", with(image(), &flipped_length)));
    let mut flipped_body = sound.clone();
    flipped_body[middle + 20] ^= 1;
    seeds.push(("flipped-body", with(image(), &flipped_body)));
    let mut bad_mark = sound.clone();
    bad_mark[MARK_OFFSET + 9] ^= 1;
    seeds.push(("bad-mark", with(image(), &bad_mark)));
    // The same faults under the seal flags, which write the checksums
    // again: the fault is then in what the checksums cover.
    let sealed = SEAL_HEADER | SEAL_MARK | SEAL_TRANSACTIONS;
    seeds.push(("sealed-sound", with(setup(sealed, 4, 10, 4, 3), &sound)));
    let mut renumbered = sound.clone();
    renumbered[middle + 11] = 9;
    seeds.push((
        "sealed-number-gap",
        with(setup(sealed, 4, 10, 4, 3), &renumbered),
    ));
    let mut resequenced = sound.clone();
    resequenced[TRANSACTIONS_OFFSET + 16 + 8] = 40;
    seeds.push((
        "sealed-out-of-sequence",
        with(setup(sealed, 4, 10, 4, 3), &resequenced),
    ));
    let mut unknown_kind = sound.clone();
    unknown_kind[middle + 16] = 9;
    seeds.push((
        "sealed-unknown-kind",
        with(setup(sealed, 4, 10, 4, 3), &unknown_kind),
    ));
    let mut other_version = sound.clone();
    other_version[9] = 2;
    seeds.push((
        "sealed-version-2",
        with(setup(sealed, 4, 10, 4, 3), &other_version),
    ));
    let mut other_object = sound;
    other_object[13] = 2;
    seeds.push((
        "sealed-other-object",
        with(setup(sealed, 4, 10, 4, 3), &other_object),
    ));
    // A last transaction whose length is all there and whose checksum
    // fails: torn while it was written, alone or before zeros.
    let mut torn_body = journal(Some((4, 10)), &three());
    let last = torn_body.len() - 1;
    torn_body[last] ^= 1;
    seeds.push(("torn-body", with(image(), &torn_body)));
    torn_body.extend_from_slice(&[0; 40]);
    seeds.push(("torn-body-zero-tail", with(image(), &torn_body)));
    // A last header of which only part was written, with nothing, zeros
    // or erased flash after it.
    let mut torn_header = journal(Some((4, 10)), &three());
    torn_header.extend_from_slice(&[0, 0, 0, 0x0f, 0, 0, 0, 0, 0, 0, 0, 8, 0, 0, 0, 0]);
    seeds.push(("torn-header", with(image(), &torn_header)));
    let mut erased_after = torn_header.clone();
    erased_after.extend_from_slice(&[0xff; 40]);
    seeds.push(("torn-header-erased-tail", with(image(), &erased_after)));
    torn_header.extend_from_slice(&[0; 40]);
    seeds.push(("torn-header-zero-tail", with(image(), &torn_header)));
    // A record holding a whole transaction numbered at the end of the
    // range, in a transaction whose header is then damaged, so the search
    // past the damage reads the record octet by octet.
    let mut forged = TransactionBuilder::new(u64::MAX);
    forged.push(&Entry::Purge).unwrap();
    let mut record = vec![0x65, 0x15];
    record.extend_from_slice(&forged.finish().unwrap());
    let mut holding = three();
    holding.insert(
        1,
        transaction(
            6,
            &[Entry::Append {
                sequence_number: 13,
                record: &record,
            }],
        ),
    );
    holding.truncate(2);
    holding.push(transaction(7, &[append(14)]));
    let mut forged_in_record = journal(Some((4, 10)), &holding);
    forged_in_record[TRANSACTIONS_OFFSET + holding[0].len() + 9] ^= 0x10;
    seeds.push(("forged-in-record", with(image(), &forged_in_record)));
    for (name, flags, cycle) in [
        ("round-the-end-32", NEAR_END, SequenceCycle::Unsigned32),
        (
            "round-the-end-64",
            NEAR_END | WIDE,
            SequenceCycle::Unsigned64,
        ),
    ] {
        let journal = journal(Some((2, cycle.last() - 2)), &round_the_end(cycle));
        seeds.push((name, with(setup(flags, 2, 2, 8, 2), &journal)));
    }
    // An Audit Log's journal, its records ones the log's applier takes:
    // sound, then with each thing only that log reads as damage.
    let audit = journal(Some((4, 10)), &audit_batches());
    let audit_setup = || setup(WIDE, 4, 10, 4, 3);
    seeds.push(("audit-sound", with(audit_setup(), &audit)));
    let mut torn_write = audit.clone();
    let last = torn_write.len() - 1;
    torn_write[last] ^= 1;
    seeds.push(("audit-torn-write", with(audit_setup(), &torn_write)));
    let mut failed = audit.clone();
    failed[TRANSACTIONS_OFFSET + 30] ^= 1;
    seeds.push(("audit-failed-checksum", with(audit_setup(), &failed)));
    let mut unheld = audit_batches();
    unheld.push(transaction(
        8,
        &[Entry::Replace {
            sequence_number: 2,
            record: &audit_record_octets(2),
        }],
    ));
    seeds.push((
        "audit-replace-unheld",
        with(audit_setup(), &journal(Some((4, 10)), &unheld)),
    ));
    seeds.push(("audit-blank", with(audit_setup(), &[])));
    seeds
}

/// The Clause 21 octets of the record the target's Audit Log image holds
/// under `sequence_number`, read out of an image of that one record: the
/// header, the counts, then the record's number, length and octets.
fn audit_record_octets(sequence_number: u64) -> Vec<u8> {
    use bacnet_objects::audit::AuditLogSnapshot;
    use bacnet_objects::snapshot::audit_log::encode_journaled;

    let slot = encode_journaled(&AuditLogSnapshot {
        object_identifier: object(),
        generation: 1,
        capacity: 1,
        log_enable: true,
        total_record_count: sequence_number,
        records: vec![super::audit_record(sequence_number)],
        completed_receipts: Vec::new(),
        description: None,
    })
    .unwrap();
    let length_at = 26 + (4 + 1 + 8 + 4) + 8;
    let length = u32::from_be_bytes(slot[length_at..length_at + 4].try_into().unwrap());
    slot[length_at + 4..][..length as usize].to_vec()
}

/// Three transactions an Audit Log writes after image 4 (count 10, three
/// of four records held): a confirmed batch with a merge and its receipt,
/// a Description, and a resize with logging off, its record and a purge.
fn audit_batches() -> Vec<Vec<u8>> {
    let state = |buffer_size, log_enable, total_record_count| {
        Entry::State(LogState {
            buffer_size,
            log_enable,
            total_record_count,
            ..LogState::default()
        })
    };
    vec![
        transaction(
            5,
            &[
                Entry::Append {
                    sequence_number: 11,
                    record: &audit_record_octets(11),
                },
                Entry::Append {
                    sequence_number: 12,
                    record: &audit_record_octets(12),
                },
                Entry::Replace {
                    sequence_number: 10,
                    record: &audit_record_octets(77),
                },
                Entry::Receipt {
                    completed_at_unix_millis: 1_700_000_000_000,
                    key: b"request",
                },
            ],
        ),
        transaction(6, &[Entry::Settings(b"\x01plant room")]),
        transaction(
            7,
            &[
                state(4, false, 12),
                Entry::Append {
                    sequence_number: 13,
                    record: &audit_record_octets(13),
                },
                state(2, false, 13),
                Entry::Purge,
                Entry::Append {
                    sequence_number: 14,
                    record: &audit_record_octets(14),
                },
            ],
        ),
    ]
}

/// The saved files hold exactly the generated seeds (with `SEEDS_WRITE`
/// set, writes them first).
#[test]
fn seeds_are_saved() {
    let write = std::env::var_os("SEEDS_WRITE").is_some();
    for (name, octets) in generated() {
        let path = directory().join(name);
        if write {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, &octets).unwrap();
        }
        let saved = fs::read(&path).unwrap_or_else(|error| {
            panic!(
                "{}: {error}; SEEDS_WRITE=1 cargo test writes it",
                path.display()
            )
        });
        assert_eq!(saved, octets, "{} is stale", path.display());
    }
}

/// Every seed file, generated or not, passes the target's check.
#[test]
fn every_seed_passes() {
    let mut seeds = 0;
    for entry in fs::read_dir(directory()).expect("the seeds directory") {
        check(&fs::read(entry.expect("a directory entry").path()).unwrap());
        seeds += 1;
    }
    assert!(seeds >= generated().len());
}

/// The seeds reach what their names say: a sound journal replays whole,
/// and each fault is the damage it names.
#[test]
fn the_seeds_are_what_they_are_named() {
    use bacnet_objects::snapshot::journal::{DamageCause, Tail};

    let outcome = |name: &str| {
        let (_, octets) = generated()
            .into_iter()
            .find(|(seed, _)| *seed == name)
            .unwrap();
        let setup = super::parse(&octets);
        let (handed, replayed) = super::lenient(&setup.journal, &setup, None).unwrap();
        (handed.len(), replayed)
    };
    let cause = |name: &str| outcome(name).1.damage.map(|damage| damage.cause);
    for sound in ["sound", "sealed-sound", "erased-tail"] {
        let (handed, replayed) = outcome(sound);
        assert_eq!(
            (handed, replayed.tail, replayed.damage),
            (3, Tail::Clean, None)
        );
    }
    assert_eq!(outcome("round-the-end-32").0, 2);
    assert_eq!(outcome("round-the-end-64").0, 2);
    assert_eq!((outcome("folded").0, outcome("folded").1.folded), (1, 2));
    assert_eq!(outcome("torn-tail").1.tail, Tail::Torn);
    assert_eq!(outcome("zero-tail").1.tail, Tail::Torn);
    for torn in ["torn-body", "torn-body-zero-tail"] {
        let (handed, replayed) = outcome(torn);
        assert_eq!(
            (handed, replayed.tail, replayed.damage),
            (2, Tail::TornWrite, None)
        );
    }
    for torn in [
        "torn-header",
        "torn-header-erased-tail",
        "torn-header-zero-tail",
    ] {
        let (handed, replayed) = outcome(torn);
        assert_eq!(
            (handed, replayed.tail, replayed.damage),
            (3, Tail::TornWrite, None)
        );
        assert_eq!(replayed.torn_record_count, replayed.replayed_record_count);
    }
    let (handed, replayed) = outcome("forged-in-record");
    let damage = replayed.damage.unwrap();
    assert_eq!(
        (handed, damage.cause, damage.later_transactions),
        (1, DamageCause::HeaderChecksum, 1)
    );
    assert_eq!(replayed.highest_number, 7);
    assert_eq!(cause("flipped-length"), Some(DamageCause::HeaderChecksum));
    assert_eq!(cause("flipped-body"), Some(DamageCause::BodyChecksum));
    assert_eq!(cause("bad-mark"), Some(DamageCause::MarkChecksum));
    assert_eq!(cause("mark-ahead"), Some(DamageCause::MarkAhead));
    assert_eq!(cause("no-image"), Some(DamageCause::NoImage));
    assert_eq!(cause("sealed-number-gap"), Some(DamageCause::Number));
    assert_eq!(
        cause("sealed-out-of-sequence"),
        Some(DamageCause::DoesNotFit)
    );
    assert_eq!(cause("sealed-unknown-kind"), Some(DamageCause::Entry));
    for refused in ["sealed-version-2", "sealed-other-object"] {
        let (_, octets) = generated()
            .into_iter()
            .find(|(seed, _)| *seed == refused)
            .unwrap();
        let setup = super::parse(&octets);
        assert!(super::lenient(&setup.journal, &setup, None).is_none());
    }
}

/// The count the no-allocation check reads does move: a check against a
/// counter that never counted would pass anything.
#[test]
fn the_allocation_count_counts() {
    let before = crate::allocations();
    let mut octets = std::hint::black_box(Vec::with_capacity(32));
    octets.push(1u8);
    assert_eq!(crate::allocations() - before, 1);
    octets.extend_from_slice(&[0; 4096]);
    assert_eq!(crate::allocations() - before, 2, "growing counts too");
}

/// The Audit Log seeds, read as that log's start reads them: the sound
/// one applies whole, and each of the others is damage to this log.
#[test]
fn the_audit_seeds_are_what_they_are_named() {
    use bacnet_objects::snapshot::audit_log::{Recovery, encode_journaled, recover};

    let read = |name: &str| -> Recovery {
        let (_, octets) = generated()
            .into_iter()
            .find(|(seed, _)| *seed == name)
            .unwrap();
        let setup = super::parse(&octets);
        let image = super::audit_image(setup.image.unwrap()).unwrap();
        let slot = encode_journaled(&image).unwrap();
        recover(object(), [Some(&slot), None], &setup.journal).unwrap()
    };
    let sound = read("audit-sound");
    assert!(!sound.damaged);
    let served = sound.snapshot.unwrap();
    assert_eq!(
        (
            served.total_record_count,
            served.capacity,
            served.log_enable
        ),
        (14, 2, false)
    );
    assert_eq!(served.records.len(), 1);
    assert_eq!(served.description.as_deref(), Some("plant room"));
    assert_eq!(served.completed_receipts.len(), 1);
    // Only its last transaction is lost to each of these.
    for (name, count) in [("audit-torn-write", 14), ("audit-replace-unheld", 14)] {
        let read = read(name);
        assert!(read.damaged, "{name}");
        assert_eq!(read.total_record_count, count, "{name}");
    }
    assert!(read("audit-failed-checksum").damaged);
    // Nothing to read a number from: past all a journal could hold.
    let blank = read("audit-blank");
    assert!(blank.damaged);
    assert!(blank.total_record_count > 10 + 300_000);
}
