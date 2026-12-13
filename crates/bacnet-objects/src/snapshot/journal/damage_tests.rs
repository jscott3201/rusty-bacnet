//! Replay of damaged and hostile journals: each refusal, what still
//! verifies after it, and how far the count may move.

use super::tests::{append, image, journal, lenient, mark, raw_transaction, strict, transaction};
use super::*;

const NARROW: SequenceCycle = SequenceCycle::Unsigned32;

/// Five transactions of one record each after image 4 (count 10).
fn five() -> Vec<Vec<u8>> {
    (0..5)
        .map(|index| transaction(5 + index, &[append(11 + index)]))
        .collect()
}

fn start() -> Image {
    image(4, 10, 8, 3)
}

/// Replay `transactions` after [`start`]: how many were handed out, and
/// the outcome.
fn replay(transactions: &[Vec<u8>]) -> (usize, Replayed) {
    let octets = journal(mark(4, 10), transactions);
    let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
    let expected = if replayed.damage.is_some() { 4 } else { 9 };
    assert!(strict(&octets, start(), NARROW, expected, 15).is_err() || replayed.damage.is_none());
    (applied.len(), replayed)
}

fn offset_of(transactions: &[Vec<u8>], index: usize) -> usize {
    TRANSACTIONS_OFFSET + transactions[..index].iter().map(Vec::len).sum::<usize>()
}

#[test]
fn a_flipped_length_is_damage_and_not_a_torn_tail() {
    // The last transaction's length, made to name more octets than the
    // file holds: without the header's own checksum this would read as a
    // tail cut short, and be cut off.
    let mut transactions = five();
    transactions[4][2] ^= 0x01;
    let (applied, replayed) = replay(&transactions);
    assert_eq!(applied, 4);
    let damage = replayed.damage.unwrap();
    assert_eq!(damage.cause, DamageCause::HeaderChecksum);
    assert_eq!(damage.offset, offset_of(&transactions, 4));
    assert_eq!(
        (replayed.tail, replayed.consumed),
        (Tail::Damaged, damage.offset)
    );
    // And in the middle, where it would hide every transaction after it.
    let mut transactions = five();
    transactions[1][3] ^= 0x40;
    let (applied, replayed) = replay(&transactions);
    assert_eq!(applied, 1);
    let damage = replayed.damage.unwrap();
    assert_eq!(
        (damage.cause, damage.later_transactions),
        (DamageCause::HeaderChecksum, 3)
    );
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (15, 9)
    );
    assert_eq!(replayed.skipped(NARROW), 4);
}

#[test]
fn any_flipped_bit_in_a_transaction_stops_replay_there_and_keeps_the_rest_in_view() {
    let sound = five();
    for index in 0..sound.len() {
        for octet in 0..sound[index].len() {
            for bit in [0x01, 0x80] {
                let mut transactions = sound.clone();
                transactions[index][octet] ^= bit;
                let (applied, replayed) = replay(&transactions);
                assert_eq!(applied, index, "transaction {index} octet {octet}");
                if index == sound.len() - 1 && octet >= TRANSACTION_HEADER_LEN {
                    // The last one, its header sound: it was being written
                    // when the power went (`edge_tests`).
                    assert_eq!((replayed.tail, replayed.damage), (Tail::TornWrite, None));
                    assert_eq!(replayed.consumed, offset_of(&sound, index));
                    continue;
                }
                let damage = replayed.damage.unwrap();
                let cause = if octet < TRANSACTION_HEADER_LEN {
                    DamageCause::HeaderChecksum
                } else {
                    DamageCause::BodyChecksum
                };
                assert_eq!(damage.cause, cause, "transaction {index} octet {octet}");
                assert_eq!(damage.offset, offset_of(&sound, index));
                assert_eq!(replayed.consumed, damage.offset);
                assert_eq!(replayed.last_number, 4 + index as u64);
                // Every transaction after the flipped one still verifies,
                // and the count goes to the last number any of them
                // carries (or stays, after the last).
                let later = (sound.len() - index - 1) as u64;
                assert_eq!(damage.later_transactions, later);
                let count = if later == 0 { 10 + index as u64 } else { 15 };
                assert_eq!(replayed.total_record_count, count);
                assert_eq!(
                    replayed.highest_number,
                    if later == 0 { 4 + index as u64 } else { 9 }
                );
            }
        }
    }
}

#[test]
fn a_length_no_writer_writes_is_damage_even_under_a_good_checksum() {
    for body_length in [0u32, MAX_BODY_LEN as u32 + 1, u32::MAX] {
        let mut header = body_length.to_be_bytes().to_vec();
        header.extend_from_slice(&7u64.to_be_bytes());
        let checksum = crate::durable::crc32(&header);
        header.extend_from_slice(&checksum.to_be_bytes());
        header.extend_from_slice(&[0; 40]);
        let mut transactions = five();
        transactions.insert(2, header);
        let (applied, replayed) = replay(&transactions);
        assert_eq!(applied, 2);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            (damage.cause, damage.later_transactions),
            (DamageCause::Length, 3),
            "{body_length}"
        );
    }
}

#[test]
fn a_number_out_of_order_is_damage() {
    let renumber = |index: usize, number: u64| {
        let mut transactions = five();
        // By hand: the builder refuses the number 0.
        let body = entry(1, &sequenced(11 + index as u64, 2, &[0x0e, 0x0f]));
        transactions[index] = raw_transaction(number, &body);
        replay(&transactions)
    };
    // The first transaction after the image must be its next.
    let (applied, replayed) = renumber(0, 6);
    assert_eq!(applied, 0);
    let damage = replayed.damage.unwrap();
    assert_eq!(damage.cause, DamageCause::FirstNumber);
    // It verifies and is above the last applied, so it counts, with the
    // four behind it.
    assert_eq!(damage.later_transactions, 5);
    assert_eq!(replayed.total_record_count, 15);

    // A gap, a repeat and a step back, later on.
    for number in [8, 6, 5, 4, 0, u64::MAX] {
        let (applied, replayed) = renumber(2, number);
        assert_eq!(applied, 2, "{number}");
        let damage = replayed.damage.unwrap();
        assert_eq!(damage.cause, DamageCause::Number, "{number}");
        // Counted only when numbered above the last one applied (6), and
        // no further above it than the file could hold transactions.
        let counted = if number == 8 { 3 } else { 2 };
        assert_eq!(damage.later_transactions, counted, "{number}");
        assert_eq!(replayed.highest_number, 9, "{number}");
    }
}

/// One entry's octets, by hand.
fn entry(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut octets = vec![kind];
    octets.extend_from_slice(payload);
    octets
}

fn sequenced(sequence_number: u64, length: u32, record: &[u8]) -> Vec<u8> {
    let mut payload = sequence_number.to_be_bytes().to_vec();
    payload.extend_from_slice(&length.to_be_bytes());
    payload.extend_from_slice(record);
    payload
}

#[test]
fn octets_that_are_not_entries_are_damage() {
    let cap = MAX_RECORD_LEN as u32;
    let key_cap = crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES as u32;
    let state = |flags: u8| {
        let mut payload = 8u32.to_be_bytes().to_vec();
        payload.push(flags);
        payload.extend_from_slice(&12u64.to_be_bytes());
        payload.extend_from_slice(&[0; 20]);
        payload
    };
    let bodies: Vec<(&str, Vec<u8>)> = vec![
        ("kind 0", entry(0, &[])),
        ("kind 7", entry(7, &[])),
        ("kind 255", entry(255, &[])),
        ("an Append cut short", entry(1, &12u64.to_be_bytes())),
        (
            "a record past the body",
            entry(1, &sequenced(12, 3, &[1, 2])),
        ),
        (
            "a record past its cap",
            entry(1, &sequenced(12, cap + 1, &[1, 2])),
        ),
        (
            "a record of 4 GiB",
            entry(2, &sequenced(11, u32::MAX, &[1, 2])),
        ),
        ("a State cut short", entry(4, &state(1)[..32])),
        ("unknown State flags", entry(4, &state(4))),
        ("settings past the body", entry(5, &[0, 0, 0, 9, 1])),
        (
            "settings past their cap",
            entry(5, &(cap + 1).to_be_bytes()),
        ),
        ("an empty receipt key", entry(6, &sequenced(5, 0, &[]))),
        (
            "a receipt key past its cap",
            entry(6, &sequenced(5, key_cap + 1, &[1])),
        ),
        ("a receipt cut short", entry(6, &[0; 11])),
        ("octets after the last entry", {
            let mut body = entry(1, &sequenced(12, 1, &[1]));
            body.push(0);
            body
        }),
    ];
    for (what, body) in bodies {
        let transactions = vec![five().remove(0), raw_transaction(6, &body)];
        let (applied, replayed) = replay(&transactions);
        assert_eq!(applied, 1, "{what}");
        let damage = replayed.damage.unwrap();
        assert_eq!(damage.cause, DamageCause::Entry, "{what}");
        assert_eq!(damage.offset, offset_of(&transactions, 1));
        // It verifies, so it is counted; what parsed of it may carry a
        // number, never one it could not read whole.
        assert_eq!(damage.later_transactions, 1, "{what}");
        assert!(replayed.total_record_count <= 12, "{what}");
    }
    // The sound forms of the same entries fit.
    let sound = vec![
        five().remove(0),
        raw_transaction(6, &entry(1, &sequenced(12, 2, &[1, 2]))),
        raw_transaction(7, &entry(4, &state(3))),
        raw_transaction(8, &entry(6, &sequenced(5, 1, &[1]))),
    ];
    let (applied, replayed) = replay(&sound);
    assert_eq!((applied, replayed.damage), (4, None));
}

#[test]
fn a_payload_past_its_cap_is_damage_even_when_all_of_it_is_there() {
    let key_cap = crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES;
    let filled = |kind: u8, length: usize| {
        let payload = vec![0x11; length];
        match kind {
            5 => entry(5, &sequenced_settings(&payload)),
            _ => entry(kind, &sequenced(12, length as u32, &payload)),
        }
    };
    for (kind, cap) in [
        (1, MAX_RECORD_LEN),
        (2, MAX_RECORD_LEN),
        (5, MAX_RECORD_LEN),
        (6, key_cap),
    ] {
        // At the cap it is an entry (whether it fits the counts or not).
        let at_cap = vec![five().remove(0), raw_transaction(6, &filled(kind, cap))];
        let cause = replay(&at_cap).1.damage.map(|damage| damage.cause);
        assert_ne!(cause, Some(DamageCause::Entry), "kind {kind}");
        // One octet more, all present under good checksums, is not.
        let past = vec![five().remove(0), raw_transaction(6, &filled(kind, cap + 1))];
        let (applied, replayed) = replay(&past);
        assert_eq!(applied, 1, "kind {kind}");
        assert_eq!(
            replayed.damage.unwrap().cause,
            DamageCause::Entry,
            "kind {kind}"
        );
    }
}

#[test]
fn an_entry_that_does_not_fit_the_counts_is_damage_and_none_of_its_transaction_applies() {
    let state = |total_record_count: u64, last_notify_record: u64, base: u64| {
        Entry::State(LogState {
            buffer_size: 8,
            total_record_count,
            last_notify_record,
            records_since_notification_from: base,
            ..LogState::default()
        })
    };
    let replace = |sequence_number: u64| Entry::Replace {
        sequence_number,
        record: &[1],
    };
    let past = u64::from(u32::MAX) + 1;
    // After the first transaction the count is 11 and four records are
    // held: 8 to 11.
    let cases: Vec<(&str, Vec<Entry<'_>>)> = vec![
        ("an Append that repeats a number", vec![append(11)]),
        ("an Append that skips a number", vec![append(13)]),
        (
            "a second Append out of sequence",
            vec![append(12), append(14)],
        ),
        ("a Replace of a record not yet written", vec![replace(12)]),
        ("a Replace after a purge", vec![Entry::Purge, replace(11)]),
        ("a State that moves the count on", vec![state(12, 0, 0)]),
        ("a State that moves the count back", vec![state(10, 0, 0)]),
        (
            "a State before the Append it counts",
            vec![state(12, 0, 0), append(12)],
        ),
        (
            "a Last_Notify_Record outside the cycle",
            vec![state(11, past, 0)],
        ),
        (
            "a notification base outside the cycle",
            vec![state(11, 0, past)],
        ),
        (
            "a sound entry before one that does not fit",
            vec![append(12), Entry::Purge, append(12)],
        ),
    ];
    for (what, entries) in cases {
        let transactions = vec![
            five().remove(0),
            transaction(6, &entries),
            transaction(7, &[Entry::Settings(&[])]),
        ];
        let (applied, replayed) = replay(&transactions);
        assert_eq!(applied, 1, "{what}");
        let damage = replayed.damage.unwrap();
        assert_eq!(damage.cause, DamageCause::DoesNotFit, "{what}");
        assert_eq!(damage.later_transactions, 2, "{what}");
        // None of the refused transaction's entries moved the counts.
        assert_eq!(replayed.replayed_record_count, 11, "{what}");
        assert_eq!(replayed.last_number, 5, "{what}");
    }
    // The fitting forms: a held record, the record just appended, a State
    // after its Append, and a resize that pushes records out.
    let fitting = vec![
        five().remove(0),
        transaction(6, &[replace(8), replace(11), append(12), replace(12)]),
        transaction(7, &[append(13), state(13, 13, 12)]),
        transaction(
            8,
            &[
                Entry::State(LogState {
                    buffer_size: 2,
                    total_record_count: 13,
                    ..LogState::default()
                }),
                replace(12),
            ],
        ),
    ];
    let (applied, replayed) = replay(&fitting);
    assert_eq!((applied, replayed.damage), (4, None));
    // After that resize only 12 and 13 are held. Which numbers a log
    // holds is the caller's to check (one that skipped numbers holds
    // records further back than it holds records), so a Replace of 11
    // passes the counts; one after a resize to no records does not.
    let mut shrunk = fitting.clone();
    shrunk.push(transaction(9, &[replace(11)]));
    assert_eq!(replay(&shrunk).1.damage, None);
    let mut emptied = fitting.clone();
    emptied.push(transaction(
        9,
        &[
            Entry::State(LogState {
                buffer_size: 0,
                total_record_count: 13,
                ..LogState::default()
            }),
            replace(13),
        ],
    ));
    assert_eq!(
        replay(&emptied).1.damage.unwrap().cause,
        DamageCause::DoesNotFit
    );
}

#[test]
fn a_log_that_has_counted_nothing_holds_nothing_to_replace() {
    // An image that claims records under a count of 0 gets none replaced.
    let replace = Entry::Replace {
        sequence_number: 1,
        record: &[],
    };
    let octets = journal(mark(4, 0), &[transaction(5, &[replace])]);
    let (applied, replayed) = lenient(&octets, Some(image(4, 0, 8, 3)), NARROW);
    assert!(applied.is_empty());
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::DoesNotFit);
}

#[test]
fn a_buffer_of_no_records_counts_and_holds_nothing() {
    let octets = journal(
        mark(4, 10),
        &[
            transaction(5, &[append(11), append(12)]),
            transaction(
                6,
                &[Entry::Replace {
                    sequence_number: 12,
                    record: &[],
                }],
            ),
        ],
    );
    let (applied, replayed) = lenient(&octets, Some(image(4, 10, 0, 0)), NARROW);
    assert_eq!(applied.len(), 1);
    assert_eq!(replayed.replayed_record_count, 12);
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::DoesNotFit);
}

/// A journal of [`five`] with the second transaction's checksum broken,
/// then `later`.
fn damaged_then(later: &[Vec<u8>]) -> Replayed {
    let mut transactions = five();
    transactions.truncate(2);
    let last = transactions[1].len() - 1;
    transactions[1][last] ^= 1;
    transactions.extend_from_slice(later);
    let (applied, replayed) = replay(&transactions);
    assert_eq!(applied, 1);
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::BodyChecksum);
    assert_eq!(replayed.replayed_record_count, 11);
    replayed
}

#[test]
fn the_count_moves_to_the_furthest_number_a_later_transaction_carries() {
    // Appends, a Replace and a State each carry one.
    let replayed = damaged_then(&[transaction(7, &[append(13), append(14)])]);
    assert_eq!(
        (replayed.total_record_count, replayed.skipped(NARROW)),
        (14, 3)
    );
    let replayed = damaged_then(&[transaction(
        7,
        &[Entry::Replace {
            sequence_number: 17,
            record: &[],
        }],
    )]);
    assert_eq!(replayed.total_record_count, 17);
    let replayed = damaged_then(&[transaction(
        7,
        &[Entry::State(LogState {
            total_record_count: 19,
            ..LogState::default()
        })],
    )]);
    assert_eq!(replayed.total_record_count, 19);
    // The furthest wins, in whatever order they come.
    let replayed = damaged_then(&[
        transaction(9, &[append(16)]),
        transaction(7, &[append(13)]),
        transaction(8, &[append(15)]),
    ]);
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (16, 9)
    );
    assert_eq!(replayed.damage.unwrap().later_transactions, 3);
    // Entries that carry none move nothing.
    let replayed = damaged_then(&[transaction(7, &[Entry::Purge, Entry::Settings(&[1])])]);
    assert_eq!(
        (replayed.total_record_count, replayed.skipped(NARROW)),
        (11, 0)
    );
}

#[test]
fn only_transactions_numbered_above_the_last_applied_move_the_count() {
    // Leftovers of a truncate that never reached the disk: numbered at or
    // below the last transaction applied (5), carrying numbers ahead.
    for stale in [5, 4, 1, 0] {
        let later = raw_transaction(stale, &entry(1, &sequenced(40, 0, &[])));
        let replayed = damaged_then(&[later]);
        assert_eq!(replayed.damage.unwrap().later_transactions, 0, "{stale}");
        assert_eq!(
            (replayed.total_record_count, replayed.highest_number),
            (11, 5)
        );
    }
}

#[test]
fn the_count_moves_no_further_than_the_octets_could_hold_records() {
    // The journal's transactions take about 200 octets: room for fewer
    // than 20 entries that carry a number.
    let reach = |later: &[Vec<u8>]| {
        let octets =
            journal(mark(4, 10), &five()[..2]).len() + later.iter().map(Vec::len).sum::<usize>();
        ((octets - TRANSACTIONS_OFFSET) / 13) as u64
    };
    let at = |sequence_number: u64| vec![transaction(7, &[append(sequence_number)])];
    let room = reach(&at(12));
    // As far as the octets reach, and not one number further.
    assert_eq!(damaged_then(&at(11 + room)).total_record_count, 11 + room);
    assert_eq!(damaged_then(&at(12 + room)).total_record_count, 11);
    // A number behind the count reads as almost a whole cycle ahead: it
    // moves nothing, and nor does one far ahead.
    for stale in [10, 5, 1, 1 << 31, u64::from(u32::MAX)] {
        let replayed = damaged_then(&at(stale));
        assert_eq!(replayed.total_record_count, 11, "{stale}");
        // The transaction itself still verifies and is counted.
        assert_eq!(replayed.damage.unwrap().later_transactions, 1);
    }
    // A number no record of this log can carry moves nothing either.
    let past = u64::from(u32::MAX) + 12;
    assert_eq!(damaged_then(&at(past)).total_record_count, 11);
}

#[test]
fn a_mark_past_the_last_applied_is_where_the_skip_counts_from() {
    // Image 30 (count 500) was lost; the older image 4 is chosen, the
    // journal was emptied under mark 30 and then damaged.
    let mut lost = transaction(31, &[append(501)]);
    lost[4] ^= 1;
    let octets = journal(
        mark(30, 500),
        &[lost, transaction(32, &[append(502), append(503)])],
    );
    let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
    assert!(applied.is_empty());
    let damage = replayed.damage.unwrap();
    assert_eq!(
        (damage.cause, damage.later_transactions),
        (DamageCause::HeaderChecksum, 1)
    );
    // 503 is three past the mark's count, far past the image's.
    assert_eq!(
        (replayed.replayed_record_count, replayed.total_record_count),
        (10, 503)
    );
    assert_eq!(replayed.highest_number, 32);

    // Without the mark the same numbers are further than the octets
    // account for, and move nothing.
    let mut unmarked = octets.clone();
    unmarked[MARK_OFFSET] ^= 1;
    let (_, replayed) = lenient(&unmarked, Some(start()), NARROW);
    assert_eq!(replayed.total_record_count, 10);

    // A mark at or below the last transaction applied is behind it.
    let mut transactions = five();
    transactions[3][0] ^= 1;
    let octets = journal(mark(6, 400), &transactions);
    let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
    assert_eq!(applied.len(), 3);
    assert_eq!(
        (replayed.replayed_record_count, replayed.total_record_count),
        (13, 15)
    );
}

#[test]
fn the_search_reads_a_verified_header_s_transaction_once() {
    // A transaction whose header verifies and whose body does not, with a
    // whole transaction lying inside that body: the search steps over the
    // body, so what lies in it is not found.
    let inner = transaction(8, &[append(13)]);
    let mut outer = raw_transaction(7, &entry(5, &sequenced_settings(&inner)));
    let last = outer.len() - 1;
    outer[last] ^= 1;
    let replayed = damaged_then(&[outer.clone(), transaction(9, &[append(14)])]);
    assert_eq!(replayed.damage.unwrap().later_transactions, 1);
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (14, 9)
    );

    // Behind a header that does not verify the search goes octet by
    // octet, and finds it.
    outer[1] ^= 1;
    let replayed = damaged_then(&[outer]);
    assert_eq!(replayed.damage.unwrap().later_transactions, 1);
    assert_eq!(
        (replayed.total_record_count, replayed.highest_number),
        (13, 8)
    );
}

fn sequenced_settings(octets: &[u8]) -> Vec<u8> {
    let mut payload = (octets.len() as u32).to_be_bytes().to_vec();
    payload.extend_from_slice(octets);
    payload
}

#[test]
fn a_journal_of_headers_that_verify_and_bodies_that_do_not_is_read_once() {
    // 4,000 headers a byte apart would each ask for a megabyte of
    // checksum if the search went back into a body it had summed.
    let mut hostile = five().remove(0);
    let mut header = (1u32 << 20).to_be_bytes().to_vec();
    header.extend_from_slice(&9u64.to_be_bytes());
    let checksum = crate::durable::crc32(&header);
    header.extend_from_slice(&checksum.to_be_bytes());
    let mut filler = Vec::new();
    while filler.len() < (1 << 20) + 4096 {
        filler.extend_from_slice(&header);
    }
    hostile.extend_from_slice(&filler);
    let whole = transaction(7, &[append(12)]);
    hostile.extend_from_slice(&whole);
    let octets = journal(mark(4, 10), &[hostile]);
    let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
    assert_eq!(applied.len(), 1);
    let damage = replayed.damage.unwrap();
    assert_eq!(damage.cause, DamageCause::BodyChecksum);
    // The first header's megabyte is stepped over; the search picks up
    // among the headers after it and ends at the whole transaction.
    assert_eq!(damage.later_transactions, 1);
    assert_eq!(replayed.total_record_count, 12);
}

/// The numbers and offsets [`transactions_after`] finds in `octets`.
fn found_after(octets: &[u8], from: usize) -> Vec<(u64, usize)> {
    transactions_after(octets, from)
        .map(|transaction| (transaction.number(), transaction.offset()))
        .collect()
}

#[test]
fn the_walk_past_damage_finds_each_whole_transaction_where_it_lies() {
    let sound = five();
    let all: Vec<(u64, usize)> = (0..5)
        .map(|index| (5 + index as u64, offset_of(&sound, index)))
        .collect();
    let octets = journal(mark(4, 10), &sound);
    assert_eq!(found_after(&octets, TRANSACTIONS_OFFSET), all);
    // From a later offset, only what lies at or after it; from inside a
    // transaction, what follows it.
    assert_eq!(found_after(&octets, offset_of(&sound, 3)), all[3..]);
    assert_eq!(found_after(&octets, offset_of(&sound, 3) + 1), all[4..]);
    assert_eq!(found_after(&octets, octets.len()), []);
    assert_eq!(found_after(&octets, octets.len() + 9), []);
    // Each one found is the transaction as written.
    for (found, written) in transactions_after(&octets, TRANSACTIONS_OFFSET).zip(&sound) {
        assert_eq!(found.encoded_len(), written.len());
        assert_eq!(found.entries().count(), 1);
    }

    // A body that fails its checksum is stepped over whole; a header that
    // fails is walked through an octet at a time. Either way the ones
    // after it are found, and the failed one is not.
    let without_second = [all[0], all[2], all[3], all[4]];
    let mut transactions = five();
    let last = transactions[1].len() - 1;
    transactions[1][last] ^= 0x01;
    let octets = journal(mark(4, 10), &transactions);
    assert_eq!(found_after(&octets, TRANSACTIONS_OFFSET), without_second);
    let mut transactions = five();
    transactions[1][5] ^= 0x10;
    let octets = journal(mark(4, 10), &transactions);
    assert_eq!(found_after(&octets, TRANSACTIONS_OFFSET), without_second);

    // Zeros where a transaction was lost, and a tail cut short.
    let mut transactions = five();
    transactions[2].fill(0);
    let mut octets = journal(mark(4, 10), &transactions);
    octets.truncate(octets.len() - 3);
    assert_eq!(
        found_after(&octets, TRANSACTIONS_OFFSET),
        [all[0], all[1], all[3]]
    );
}
