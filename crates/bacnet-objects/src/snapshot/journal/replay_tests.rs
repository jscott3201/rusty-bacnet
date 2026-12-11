//! Replay of sound journals and of journals cut short: what is handed
//! out, where a tail is cut, the mark, the header, the strict replay, and
//! the numbers at the ends of their cycles.

use proptest::prelude::*;

use super::tests::{Applied, append, image, journal, lenient, log, mark, strict, transaction};
use super::*;
use crate::snapshot::PersistenceErrorKind;

const NARROW: SequenceCycle = SequenceCycle::Unsigned32;
const WIDE: SequenceCycle = SequenceCycle::Unsigned64;

/// Three transactions after image 4 (count 10, three of four held): two
/// records, a purge with its record and state, and a settings change.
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
                    total_record_count: 13,
                    ..LogState::default()
                }),
            ],
        ),
        transaction(7, &[Entry::Settings(&[9, 9, 9])]),
    ]
}

fn after_four() -> Option<Image> {
    Some(image(4, 10, 4, 3))
}

fn numbers(applied: &Applied<'_>) -> Vec<u64> {
    applied.iter().map(|(number, _)| *number).collect()
}

#[test]
fn a_sound_journal_replays_every_transaction_after_the_image() {
    let octets = journal(mark(4, 10), &three());
    let (applied, replayed) = lenient(&octets, after_four(), NARROW);
    assert_eq!(numbers(&applied), [5, 6, 7]);
    assert_eq!(applied[0].1, [append(11), append(12)]);
    assert_eq!(
        replayed,
        Replayed {
            head: Head::Written,
            mark: MarkState::At(mark(4, 10).unwrap()),
            applied: 3,
            folded: 0,
            last_number: 7,
            highest_number: 7,
            replayed_record_count: 13,
            total_record_count: 13,
            consumed: octets.len(),
            tail: Tail::Clean,
            damage: None,
        }
    );
    assert_eq!(replayed.skipped(NARROW), 0);
    assert_eq!(strict(&octets, after_four().unwrap(), NARROW, 7, 13), Ok(3));
}

#[test]
fn transactions_the_image_holds_are_stepped_over() {
    // The image is 6: a checkpoint whose mark and truncate never reached
    // the disk leaves 5 and 6 behind, under the old mark.
    let octets = journal(mark(4, 10), &three());
    let (applied, replayed) = lenient(&octets, Some(image(6, 13, 4, 1)), NARROW);
    assert_eq!(numbers(&applied), [7]);
    assert_eq!((replayed.folded, replayed.applied), (2, 1));
    assert_eq!(replayed.damage, None);
    assert_eq!(
        (replayed.tail, replayed.consumed),
        (Tail::Clean, octets.len())
    );

    // The image is 7: nothing to apply, and the mark below it says the
    // empty is still to finish.
    let (applied, replayed) = lenient(&octets, Some(image(7, 13, 4, 1)), NARROW);
    assert!(applied.is_empty());
    assert_eq!((replayed.folded, replayed.last_number), (3, 7));
    assert_eq!(replayed.mark, MarkState::At(mark(4, 10).unwrap()));
    assert_eq!(replayed.damage, None);
    assert_eq!(replayed.total_record_count, 13);
}

#[test]
fn no_journal_yet_replays_as_an_empty_one() {
    let whole = journal(None, &[]);
    for blank in [
        &[][..],
        &[0xff; 7][..],
        &[0xff; 4096][..],
        &[0; 4096][..],
        &whole[..1],
        &whole[..17],
    ] {
        for start in [None, Some(image(1, 0, 4, 0))] {
            let (applied, replayed) = lenient(blank, start, NARROW);
            assert!(applied.is_empty());
            assert_eq!(
                (replayed.head, replayed.mark),
                (Head::Blank, MarkState::Zero)
            );
            assert_eq!((replayed.tail, replayed.consumed), (Tail::Clean, 0));
            assert_eq!(replayed.damage, None, "{} octets", blank.len());
        }
        // A checkpoint never runs before the journal has its header.
        assert!(strict(blank, image(1, 0, 4, 0), NARROW, 1, 0).is_err());
    }
    // A first open that got as far as the file: nothing to replay, no
    // damage, with or without its first image.
    for start in [None, Some(image(1, 0, 4, 0))] {
        let (_, replayed) = lenient(&whole, start, NARROW);
        assert_eq!(
            (replayed.head, replayed.mark),
            (Head::Written, MarkState::Zero)
        );
        assert_eq!((replayed.damage, replayed.consumed), (None, whole.len()));
    }
}

#[test]
fn a_sound_journal_of_another_object_or_version_is_refused() {
    let octets = journal(mark(4, 10), &three());
    let other = bacnet_types::primitives::ObjectIdentifier::new(
        bacnet_types::enums::ObjectType::TREND_LOG,
        2,
    )
    .unwrap();
    let refused = |object, octets: &[u8]| {
        let lenient = LenientReplay::new(object, octets, after_four(), NARROW)
            .unwrap_err()
            .kind();
        let strict = StrictReplay::new(object, octets, after_four().unwrap(), NARROW)
            .unwrap_err()
            .kind();
        assert_eq!(lenient, strict);
        lenient
    };
    assert_eq!(refused(other, &octets), PersistenceErrorKind::OtherObject);

    // Version 2, with the checksum a version 2 writer would give it.
    let mut newer = octets.clone();
    newer[8..10].copy_from_slice(&2u16.to_be_bytes());
    let checksum = crate::durable::crc32(&newer[..14]);
    newer[14..18].copy_from_slice(&checksum.to_be_bytes());
    assert_eq!(
        refused(log(), &newer),
        PersistenceErrorKind::UnknownVersion(2)
    );
    // The same octets without the checksum are damage, not a version.
    let mut flipped = octets.clone();
    flipped[9] = 2;
    assert!(LenientReplay::new(log(), &flipped, after_four(), NARROW).is_ok());
}

#[test]
fn a_damaged_header_replays_nothing_and_counts_what_verifies() {
    let sound = journal(mark(4, 10), &three());
    let mut wrong_tag = sound.clone();
    wrong_tag[..8].copy_from_slice(b"RBLOGS01");
    let checksum = crate::durable::crc32(&wrong_tag[..14]);
    wrong_tag[14..18].copy_from_slice(&checksum.to_be_bytes());
    let mut flipped = sound.clone();
    flipped[12] ^= 1;
    for octets in [wrong_tag, flipped, sound[1..].to_vec(), vec![7; 9]] {
        let (applied, replayed) = lenient(&octets, after_four(), NARROW);
        assert!(applied.is_empty());
        let damage = replayed.damage.unwrap();
        assert_eq!((damage.cause, damage.offset), (DamageCause::Header, 0));
        assert_eq!((replayed.tail, replayed.consumed), (Tail::Damaged, 0));
        assert_eq!(replayed.replayed_record_count, 10);
        assert!(strict(&octets, after_four().unwrap(), NARROW, 4, 10).is_err());
    }
    // With the header alone damaged, the transactions behind it still
    // verify: they are counted and the numbers they carry are skipped.
    let mut flipped = sound.clone();
    flipped[12] ^= 1;
    let (_, replayed) = lenient(&flipped, after_four(), NARROW);
    assert_eq!(replayed.damage.unwrap().later_transactions, 3);
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (13, 7)
    );
    assert_eq!(replayed.skipped(NARROW), 3);
}

/// The transactions of `transactions` that end at or before `cut`, and
/// where the last of them ends.
fn whole_before(transactions: &[Vec<u8>], cut: usize) -> (usize, usize) {
    let mut end = TRANSACTIONS_OFFSET;
    let mut count = 0;
    for transaction in transactions {
        if end + transaction.len() > cut {
            break;
        }
        end += transaction.len();
        count += 1;
    }
    (count, end)
}

/// Replay every prefix of the journal of `transactions` after `start`:
/// each hands out exactly the transactions it holds whole, in order, and
/// cuts after the last of them.
fn check_every_cut(
    start: Image,
    transactions: &[Vec<u8>],
    cycle: SequenceCycle,
) -> Result<(), TestCaseError> {
    let whole = journal(
        mark(start.generation, start.total_record_count),
        transactions,
    );
    let (all, _) = lenient(&whole, Some(start), cycle);
    prop_assert_eq!(all.len(), transactions.len());
    for cut in 0..=whole.len() {
        let (applied, replayed) = lenient(&whole[..cut], Some(start), cycle);
        let (count, end) = whole_before(transactions, cut);
        prop_assert_eq!(&applied[..], &all[..count], "cut at {}", cut);
        prop_assert_eq!(replayed.applied, count as u64);
        prop_assert!(replayed.consumed <= cut);
        if cut < HEADER_LEN {
            prop_assert_eq!(replayed.head, Head::Blank);
            prop_assert_eq!(replayed.damage, None);
        } else if cut >= TRANSACTIONS_OFFSET {
            prop_assert_eq!(replayed.damage, None, "cut at {}", cut);
            prop_assert_eq!(replayed.consumed, end, "cut at {}", cut);
            let tail = if cut == end { Tail::Clean } else { Tail::Torn };
            prop_assert_eq!(replayed.tail, tail, "cut at {}", cut);
            // A checkpoint takes the journal only when it is whole.
            let last = all[..count].last().map_or(start.generation, |last| last.0);
            let strict = strict(
                &whole[..cut],
                start,
                cycle,
                last,
                replayed.total_record_count,
            );
            prop_assert_eq!(strict.is_ok(), cut == end, "cut at {}", cut);
        }
    }
    Ok(())
}

#[test]
fn a_cut_at_every_octet_replays_the_whole_transactions_before_it() {
    check_every_cut(after_four().unwrap(), &three(), NARROW).unwrap();
    // The Audit Log's entries, numbered round the end of its cycle.
    let last = u64::MAX;
    let transactions = vec![
        transaction(
            3,
            &[
                append(last),
                Entry::Replace {
                    sequence_number: last - 1,
                    record: &[1, 2, 3],
                },
                Entry::Receipt {
                    completed_at_unix_millis: 5,
                    key: b"key",
                },
            ],
        ),
        transaction(4, &[append(1), append(2)]),
        transaction(
            5,
            &[Entry::Replace {
                sequence_number: last,
                record: &[],
            }],
        ),
    ];
    check_every_cut(image(2, last - 1, 8, 2), &transactions, WIDE).unwrap();
}

/// A run of transactions that fits a log starting at `image`: each entry
/// is drawn from `choices` and made to fit the counts so far.
fn fitting(start: Image, cycle: SequenceCycle, choices: &[(u8, u8)]) -> Vec<Vec<u8>> {
    let record = [0x5a; 5];
    let mut count = start.total_record_count;
    let mut held = start.held;
    let mut buffer_size = start.buffer_size;
    let mut number = start.generation;
    let mut transactions = Vec::new();
    for group in choices.chunks(3) {
        let mut entries = Vec::new();
        for &(kind, size) in group {
            let record = &record[..usize::from(size % 6)];
            entries.push(match kind % 6 {
                0 | 1 => {
                    count = cycle.next(count).unwrap();
                    held = (held + 1).min(buffer_size);
                    Entry::Append {
                        sequence_number: count,
                        record,
                    }
                }
                2 if held > 0 => Entry::Replace {
                    sequence_number: count,
                    record,
                },
                3 => {
                    held = 0;
                    Entry::Purge
                }
                4 => {
                    buffer_size = u32::from(size % 5);
                    held = held.min(buffer_size);
                    Entry::State(LogState {
                        buffer_size,
                        log_enable: size & 1 != 0,
                        stop_when_full: size & 2 != 0,
                        total_record_count: count,
                        ..LogState::default()
                    })
                }
                5 => Entry::Receipt {
                    completed_at_unix_millis: u64::from(size),
                    key: &[1],
                },
                _ => Entry::Settings(record),
            });
        }
        number += 1;
        transactions.push(transaction(number, &entries));
    }
    transactions
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Lenient replay of any prefix of a valid journal hands out a prefix
    /// of its transactions, whatever the entries and wherever the numbers
    /// stand in their cycle.
    #[test]
    fn any_prefix_of_a_valid_journal_replays_a_prefix_of_its_transactions(
        choices in prop::collection::vec((any::<u8>(), any::<u8>()), 1..12),
        wide in any::<bool>(),
        back in 0u64..6,
        generation in 1u64..1000,
        buffer_size in 0u32..4,
    ) {
        let cycle = if wide { WIDE } else { NARROW };
        // Within five numbers of the cycle's end, so runs cross it.
        let count = cycle.last() - back;
        let start = image(generation, count, buffer_size, buffer_size.min(2));
        check_every_cut(start, &fitting(start, cycle, &choices), cycle)?;
    }
}

#[test]
fn a_tail_never_written_whole_is_cut_and_is_not_damage() {
    let sound = journal(mark(4, 10), &three());
    let next = transaction(8, &[append(14)]);
    let mut long_zero = sound.clone();
    long_zero.extend_from_slice(&[0; 5000]);
    let mut header_only = sound.clone();
    header_only.extend_from_slice(&next[..TRANSACTION_HEADER_LEN]);
    let mut short_body = sound.clone();
    short_body.extend_from_slice(&next[..next.len() - 1]);
    let mut few = sound.clone();
    few.extend_from_slice(&[0xab; 15]);
    for torn in [long_zero, header_only, short_body, few] {
        let (applied, replayed) = lenient(&torn, after_four(), NARROW);
        assert_eq!(numbers(&applied), [5, 6, 7]);
        assert_eq!(
            (replayed.tail, replayed.consumed),
            (Tail::Torn, sound.len())
        );
        assert_eq!(replayed.damage, None);
        assert!(strict(&torn, after_four().unwrap(), NARROW, 7, 13).is_err());
    }
}

#[test]
fn erased_flash_ends_a_journal_only_if_every_octet_left_is_erased() {
    let sound = journal(mark(4, 10), &three());
    for erased in [1, 15, 16, 20, 5000] {
        let mut octets = sound.clone();
        octets.extend(core::iter::repeat_n(0xff, erased));
        let (applied, replayed) = lenient(&octets, after_four(), NARROW);
        assert_eq!(numbers(&applied), [5, 6, 7]);
        assert_eq!(
            (replayed.tail, replayed.consumed),
            (Tail::Clean, sound.len())
        );
        assert_eq!(replayed.damage, None);
        assert_eq!(strict(&octets, after_four().unwrap(), NARROW, 7, 13), Ok(3));
    }
    // One octet that is neither, anywhere in the remainder, and it is
    // damage: for a zero remainder as for an erased one.
    for fill in [0xff, 0] {
        for (length, odd) in [(16, 0), (16, 15), (5000, 20), (5000, 4999)] {
            let mut octets = sound.clone();
            octets.extend(core::iter::repeat_n(fill, length));
            octets[sound.len() + odd] = 0x5a;
            let (applied, replayed) = lenient(&octets, after_four(), NARROW);
            assert_eq!(numbers(&applied), [5, 6, 7]);
            let damage = replayed.damage.unwrap();
            assert_eq!(damage.cause, DamageCause::HeaderChecksum, "{fill:#x} {odd}");
            assert_eq!(
                (damage.offset, replayed.consumed),
                (sound.len(), sound.len())
            );
            assert_eq!(replayed.tail, Tail::Damaged);
        }
    }
}

#[test]
fn a_torn_or_bad_mark_still_replays_every_transaction() {
    let sound = journal(mark(4, 10), &three());
    // A flipped bit in each field, a mark half rewritten for a later
    // image, an erased one, and one with generation 0 under a good
    // checksum.
    let mut marks = Vec::new();
    for at in [MARK_OFFSET, MARK_OFFSET + 9, MARK_OFFSET + 17] {
        let mut octets = sound.clone();
        octets[at] ^= 0x10;
        marks.push(octets);
    }
    let mut half = sound.clone();
    half[MARK_OFFSET..MARK_OFFSET + 12]
        .copy_from_slice(&mark(9, 20).unwrap().encode().unwrap()[..12]);
    marks.push(half);
    let mut erased = sound.clone();
    erased[MARK_OFFSET..TRANSACTIONS_OFFSET].fill(0xff);
    marks.push(erased);
    let mut unnumbered = sound.clone();
    let checksum = crate::durable::crc32(&[0; 16]);
    unnumbered[MARK_OFFSET..MARK_OFFSET + 16].fill(0);
    unnumbered[MARK_OFFSET + 16..MARK_OFFSET + 20].copy_from_slice(&checksum.to_be_bytes());
    marks.push(unnumbered);
    for octets in marks {
        let (applied, replayed) = lenient(&octets, after_four(), NARROW);
        assert_eq!(numbers(&applied), [5, 6, 7]);
        assert_eq!(replayed.mark, MarkState::Bad);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            (damage.cause, damage.offset, damage.later_transactions),
            (DamageCause::MarkChecksum, MARK_OFFSET, 0)
        );
        assert_eq!(
            (replayed.tail, replayed.consumed),
            (Tail::Clean, octets.len())
        );
        assert_eq!(
            (replayed.total_record_count, replayed.skipped(NARROW)),
            (13, 0)
        );
        assert!(strict(&octets, after_four().unwrap(), NARROW, 7, 13).is_err());
    }
    // The padding after the mark's checksum is not read.
    let mut padded = sound.clone();
    padded[TRANSACTIONS_OFFSET - 1] = 0xee;
    assert_eq!(lenient(&padded, after_four(), NARROW).1.damage, None);
}

#[test]
fn a_mark_for_a_newer_image_never_stops_replay_and_only_moves_the_count() {
    // Image 9 (count 20) was lost, after its mark reached the disk and
    // its truncate did not: the older image 4 is chosen, and the journal
    // still chains from it, past the mark.
    let mut transactions = three();
    transactions.push(transaction(8, &(14..=22).map(append).collect::<Vec<_>>()));
    transactions.push(transaction(9, &[append(23)]));
    transactions.push(transaction(10, &[append(24)]));
    let octets = journal(mark(9, 23), &transactions);
    let (applied, replayed) = lenient(&octets, after_four(), NARROW);
    assert_eq!(numbers(&applied), [5, 6, 7, 8, 9, 10]);
    let damage = replayed.damage.unwrap();
    assert_eq!(damage.cause, DamageCause::MarkAhead);
    assert_eq!(replayed.tail, Tail::Clean);
    // Replay went past the mark, so its count moves nothing back.
    assert_eq!(
        (replayed.replayed_record_count, replayed.total_record_count),
        (24, 24)
    );
    assert_eq!(replayed.highest_number, 10);

    // The truncate did reach the disk: nothing chains, and the count
    // goes to the mark's, so the lost numbers are skipped.
    let emptied = journal(mark(9, 23), &[]);
    let (applied, replayed) = lenient(&emptied, after_four(), NARROW);
    assert!(applied.is_empty());
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::MarkAhead);
    assert_eq!(
        (replayed.replayed_record_count, replayed.total_record_count),
        (10, 23)
    );
    assert_eq!((replayed.skipped(NARROW), replayed.highest_number), (13, 9));
    assert_eq!(replayed.last_number, 4);

    // Emptied, then appended to: the first transaction is not the
    // image's next, and the numbers it and the mark carry are skipped.
    let appended = journal(mark(9, 23), &[transaction(10, &[append(24), append(25)])]);
    let (applied, replayed) = lenient(&appended, after_four(), NARROW);
    assert!(applied.is_empty());
    let damage = replayed.damage.unwrap();
    assert_eq!(
        (damage.cause, damage.offset, damage.later_transactions),
        (DamageCause::FirstNumber, TRANSACTIONS_OFFSET, 1)
    );
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (25, 10)
    );
    assert_eq!(replayed.consumed, TRANSACTIONS_OFFSET);
}

#[test]
fn without_an_image_nothing_replays_and_any_content_is_damage() {
    // An unfinished first open: a zero mark and no transaction.
    let (_, replayed) = lenient(&journal(None, &[]), None, NARROW);
    assert_eq!(replayed.damage, None);

    // Both images lost under an emptied journal: the mark keeps the count.
    let emptied = journal(mark(9, 23), &[]);
    let (applied, replayed) = lenient(&emptied, None, NARROW);
    assert!(applied.is_empty());
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::NoImage);
    assert_eq!(
        (replayed.replayed_record_count, replayed.total_record_count),
        (0, 23)
    );
    assert_eq!(replayed.highest_number, 9);

    // And under one with transactions: none is replayed onto an empty
    // log, and the numbers they carry are skipped.
    let octets = journal(mark(4, 10), &three());
    let (applied, replayed) = lenient(&octets, None, NARROW);
    assert!(applied.is_empty());
    let damage = replayed.damage.unwrap();
    assert_eq!(
        (damage.cause, damage.offset, damage.later_transactions),
        (DamageCause::NoImage, TRANSACTIONS_OFFSET, 3)
    );
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (13, 7)
    );
    assert_eq!((replayed.applied, replayed.last_number), (0, 0));
}

#[test]
fn strict_replay_takes_only_a_whole_journal_ending_where_the_writer_is() {
    let start = after_four().unwrap();
    let octets = journal(mark(4, 10), &three());
    assert_eq!(strict(&octets, start, NARROW, 7, 13), Ok(3));
    // Not the last transaction handed to storage, or not its count.
    for (number, count) in [(6, 13), (8, 13), (7, 12), (7, 14)] {
        let error = strict(&octets, start, NARROW, number, count).unwrap_err();
        assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
    }
    // An emptied journal is whole, and ends at its image.
    assert_eq!(
        strict(&journal(mark(4, 10), &[]), start, NARROW, 4, 10),
        Ok(0)
    );

    // No stepping over: a transaction the image holds is refused.
    assert!(strict(&octets, image(5, 12, 4, 4), NARROW, 7, 13).is_err());
    // The mark must be the image's: not zero, not another generation, not
    // another count.
    for other in [None, mark(3, 10), mark(5, 10), mark(4, 9)] {
        let octets = journal(other, &three());
        assert!(strict(&octets, start, NARROW, 7, 13).is_err(), "{other:?}");
    }
    // A caller's refusal fails it.
    let mut replay = StrictReplay::new(log(), &octets, start, NARROW).unwrap();
    assert_eq!(
        replay.next().map(|transaction| transaction.number()),
        Some(5)
    );
    replay.refuse("record does not decode");
    assert_eq!(replay.next(), None);
    let error = replay.finish(4, 10).unwrap_err();
    assert_eq!(error.kind(), PersistenceErrorKind::Damaged);
    assert!(
        error.to_string().contains("record does not decode"),
        "{error}"
    );
}

#[test]
fn a_refused_transaction_is_taken_back_and_ends_the_walk() {
    let octets = journal(mark(4, 10), &three());
    let first_len = three()[0].len();
    let mut replay = LenientReplay::new(log(), &octets, after_four(), NARROW).unwrap();
    // Nothing handed out yet: nothing to refuse.
    replay.refuse("too early");
    assert_eq!(replay.next_transaction().map(|t| t.number()), Some(5));
    let second = replay.next_transaction().unwrap();
    assert_eq!(
        (second.number(), second.offset()),
        (6, TRANSACTIONS_OFFSET + first_len)
    );
    assert_eq!(second.encoded_len(), three()[1].len());
    replay.refuse("record does not decode");
    assert_eq!(replay.next_transaction(), None);
    // A second refusal has nothing to take back.
    replay.refuse("again");
    let replayed = replay.finish();
    assert_eq!((replayed.applied, replayed.last_number), (1, 5));
    assert_eq!(replayed.replayed_record_count, 12);
    assert_eq!(replayed.consumed, TRANSACTIONS_OFFSET + first_len);
    let damage = replayed.damage.unwrap();
    assert_eq!(damage.cause, DamageCause::Refused("record does not decode"));
    assert_eq!(
        (damage.offset, damage.later_transactions),
        (replayed.consumed, 2)
    );
    // The refused transaction's record number is skipped with the rest.
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (13, 7)
    );
}

#[test]
fn finish_reads_on_through_what_was_not_asked_for() {
    let octets = journal(mark(4, 10), &three());
    let mut replay = LenientReplay::new(log(), &octets, after_four(), NARROW).unwrap();
    assert!(replay.next().is_some());
    let replayed = replay.finish();
    assert_eq!((replayed.applied, replayed.last_number), (3, 7));
}

#[test]
fn record_numbers_wrap_at_the_end_of_each_cycle() {
    for cycle in [NARROW, WIDE] {
        let last = cycle.last();
        // An Append takes the last number, and the next takes 1.
        let transactions = vec![
            transaction(3, &[append(last)]),
            transaction(4, &[append(1), append(2)]),
            // The newest three are held: 2, 1 and the last number.
            transaction(
                5,
                &[
                    Entry::Replace {
                        sequence_number: last,
                        record: &[1],
                    },
                    Entry::Replace {
                        sequence_number: 1,
                        record: &[1],
                    },
                ],
            ),
        ];
        let start = image(2, last - 1, 3, 3);
        let octets = journal(mark(2, last - 1), &transactions);
        let (applied, replayed) = lenient(&octets, Some(start), cycle);
        assert_eq!(numbers(&applied), [3, 4, 5]);
        assert_eq!((replayed.total_record_count, replayed.damage), (2, None));
        assert_eq!(strict(&octets, start, cycle, 5, 2), Ok(3));

        // The record before those, pushed out, is no longer held; nor is
        // 0, or a number past the newest.
        for gone in [last - 1, 0, 3] {
            // By hand: the builder refuses the number 0.
            let mut body = vec![2];
            body.extend_from_slice(&gone.to_be_bytes());
            body.extend_from_slice(&[0, 0, 0, 1, 1]);
            let mut transactions = transactions.clone();
            transactions[2] = raw_transaction(5, &body);
            let octets = journal(mark(2, last - 1), &transactions);
            let (applied, replayed) = lenient(&octets, Some(start), cycle);
            assert_eq!(numbers(&applied), [3, 4]);
            assert_eq!(replayed.damage.unwrap().cause, DamageCause::DoesNotFit);
        }

        // After the last number comes 1: not 0, not one more, not 2.
        // Number 0 can't be built, so the entry is put together by hand.
        for wrong in [0, last.wrapping_add(1), 2] {
            let mut body = vec![1];
            body.extend_from_slice(&wrong.to_be_bytes());
            body.extend_from_slice(&[0; 4]);
            let octets = journal(mark(2, last), &[raw_transaction(3, &body)]);
            let (applied, replayed) = lenient(&octets, Some(image(2, last, 3, 3)), cycle);
            assert!(applied.is_empty(), "{wrong}");
            assert_eq!(replayed.damage.unwrap().cause, DamageCause::DoesNotFit);
        }
    }
    // A number past a 32-bit log's cycle fits nowhere in it.
    let past = u64::from(u32::MAX) + 1;
    let octets = journal(mark(2, past - 1), &[transaction(3, &[append(past)])]);
    let (applied, replayed) = lenient(&octets, Some(image(2, past - 1, 3, 3)), NARROW);
    assert!(applied.is_empty());
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::DoesNotFit);
}

/// A transaction with `body` as it stands, both checksums right.
pub(super) fn raw_transaction(number: u64, body: &[u8]) -> Vec<u8> {
    let mut octets = (body.len() as u32).to_be_bytes().to_vec();
    octets.extend_from_slice(&number.to_be_bytes());
    let checksum = crate::durable::crc32(&octets);
    octets.extend_from_slice(&checksum.to_be_bytes());
    octets.extend_from_slice(body);
    let checksum = crate::durable::crc32(&octets);
    octets.extend_from_slice(&checksum.to_be_bytes());
    octets
}

#[test]
fn the_skip_goes_forward_round_the_end_of_each_cycle() {
    for cycle in [NARROW, WIDE] {
        let last = cycle.last();
        // Replayed to one before the last number; transaction 4 is lost
        // to damage, and 5 shows the log reached 2.
        let mut lost = transaction(4, &[append(last), append(1)]);
        lost[20] ^= 0xff;
        let transactions = vec![
            transaction(3, &[append(last - 1)]),
            lost,
            transaction(5, &[append(2)]),
        ];
        let start = image(2, last - 2, 3, 3);
        let octets = journal(mark(2, last - 2), &transactions);
        let (applied, replayed) = lenient(&octets, Some(start), cycle);
        assert_eq!(numbers(&applied), [3]);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            (damage.cause, damage.later_transactions),
            (DamageCause::BodyChecksum, 1)
        );
        assert_eq!(replayed.replayed_record_count, last - 1);
        assert_eq!(replayed.total_record_count, 2);
        assert_eq!(replayed.skipped(cycle), 3);
    }
}

#[test]
fn transaction_numbers_end_at_the_largest() {
    let octets = journal(
        mark(u64::MAX - 2, 10),
        &[
            transaction(u64::MAX - 1, &[append(11)]),
            transaction(u64::MAX, &[append(12)]),
        ],
    );
    let start = image(u64::MAX - 2, 10, 4, 3);
    let (applied, replayed) = lenient(&octets, Some(start), NARROW);
    assert_eq!(numbers(&applied), [u64::MAX - 1, u64::MAX]);
    assert_eq!((replayed.last_number, replayed.damage), (u64::MAX, None));
    assert_eq!(strict(&octets, start, NARROW, u64::MAX, 12), Ok(2));

    // Nothing follows the largest number: whatever comes next is out of
    // order.
    for next in [0, 1, u64::MAX] {
        let mut more = octets.clone();
        more.extend(raw_transaction(next, &[3]));
        let (applied, replayed) = lenient(&more, Some(start), NARROW);
        assert_eq!(applied.len(), 2);
        assert_eq!(
            replayed.damage.unwrap().cause,
            DamageCause::Number,
            "{next}"
        );
    }
}

#[test]
fn what_replay_hands_out_builds_a_journal_that_replays_the_same() {
    // A damaged journal: what replayed from it is itself a sound journal.
    let mut transactions = three();
    transactions[2][3] ^= 1;
    let octets = journal(mark(4, 10), &transactions);
    let (applied, replayed) = lenient(&octets, after_four(), NARROW);
    assert_eq!(numbers(&applied), [5, 6]);
    let rebuilt: Vec<Vec<u8>> = applied
        .iter()
        .map(|(number, entries)| transaction(*number, entries))
        .collect();
    let rebuilt = journal(mark(4, 10), &rebuilt);
    assert_eq!(rebuilt[..], octets[..replayed.consumed]);
    let (again, sound) = lenient(&rebuilt, after_four(), NARROW);
    assert_eq!(again, applied);
    assert_eq!((sound.tail, sound.damage), (Tail::Clean, None));
    assert_eq!(sound.total_record_count, replayed.replayed_record_count);
    assert_eq!(
        strict(
            &rebuilt,
            after_four().unwrap(),
            NARROW,
            6,
            sound.total_record_count
        ),
        Ok(2)
    );
}
