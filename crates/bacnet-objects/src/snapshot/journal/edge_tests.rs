//! Replay's edges: how far a number found after damage is believed, a
//! last transaction torn in its body, and a replay ended early or refused
//! late.

use super::tests::{
    append, image, journal, lenient, log, mark, raw_transaction, strict, transaction,
};
use super::*;

const NARROW: SequenceCycle = SequenceCycle::Unsigned32;
const WIDE: SequenceCycle = SequenceCycle::Unsigned64;

/// Five transactions of one record each after image 4 (count 10).
fn five() -> Vec<Vec<u8>> {
    (0..5)
        .map(|index| transaction(5 + index, &[append(11 + index)]))
        .collect()
}

fn start() -> Image {
    image(4, 10, 8, 3)
}

fn offset_of(transactions: &[Vec<u8>], index: usize) -> usize {
    TRANSACTIONS_OFFSET + transactions[..index].iter().map(Vec::len).sum::<usize>()
}

/// [`five`], its third transaction's record holding `inside` and its
/// header then damaged, under `mark`: what replays, with the journal's
/// length.
fn with_record_holding(inside: &[u8], mark: Option<Mark>, cycle: SequenceCycle) -> (Replayed, u64) {
    let mut record = vec![0x65, 0x19, 0, 0, 0, 0];
    record.extend_from_slice(inside);
    let mut transactions = five();
    transactions[2] = transaction(
        7,
        &[Entry::Append {
            sequence_number: 13,
            record: &record,
        }],
    );
    // Sound, the record is only a record.
    let octets = journal(mark, &transactions);
    let (applied, sound) = lenient(&octets, Some(start()), cycle);
    assert_eq!((applied.len(), sound.last_number), (5, 9));
    // One bit of its transaction's header, and the search reads the
    // record octet by octet.
    transactions[2][9] ^= 0x10;
    let octets = journal(mark, &transactions);
    let (applied, replayed) = lenient(&octets, Some(start()), cycle);
    assert_eq!(applied.len(), 2);
    assert_eq!(replayed.last_number, 6);
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::HeaderChecksum);
    (replayed, octets.len() as u64)
}

#[test]
fn a_transaction_forged_inside_a_record_cannot_end_the_numbers() {
    // What a peer can have a log record: 21 octets that are a whole
    // transaction, one Purge, numbered at the very end of the range, with
    // both checksums right.
    let forged = raw_transaction(u64::MAX, &[3]);
    let mut by_hand = vec![0, 0, 0, 1];
    by_hand.extend_from_slice(&[0xff; 8]);
    let checksum = crate::durable::crc32(&by_hand);
    by_hand.extend_from_slice(&checksum.to_be_bytes());
    by_hand.push(3);
    let checksum = crate::durable::crc32(&by_hand);
    by_hand.extend_from_slice(&checksum.to_be_bytes());
    assert_eq!((forged.len(), &forged), (21, &by_hand));

    for cycle in [NARROW, WIDE] {
        let (replayed, _) = with_record_holding(&forged, mark(4, 10), cycle);
        // The two real transactions after the damage count; the forged
        // one does not, and the next number is still one a store can
        // give out.
        assert_eq!(replayed.damage.unwrap().later_transactions, 2);
        assert_eq!(replayed.highest_number, 9);
        assert_eq!(replayed.total_record_count, 15);
    }
}

#[test]
fn a_number_found_after_damage_counts_as_far_as_the_file_could_have_taken_it() {
    let room = |length: u64| (length - TRANSACTIONS_OFFSET as u64) / 21;
    // From the last transaction replayed (6).
    let (_, length) = with_record_holding(&raw_transaction(1, &[3]), mark(4, 10), NARROW);
    let bound = 6 + room(length);
    assert!(bound > 9, "the test's own transactions lie inside it");
    // A length that tells the smallest transaction's 21 octets from 20.
    assert_ne!(room(length), (length - TRANSACTIONS_OFFSET as u64) / 20);
    for (number, counted) in [(bound, true), (bound + 1, false), (bound - 1, true)] {
        let inside = raw_transaction(number, &[3]);
        let (replayed, same) = with_record_holding(&inside, mark(4, 10), NARROW);
        assert_eq!(same, length);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            damage.later_transactions,
            2 + u64::from(counted),
            "{number}"
        );
        let highest = if counted { number } else { 9 };
        assert_eq!(replayed.highest_number, highest, "{number}");
    }

    // From a mark that verifies and names a later image: the journal's
    // transactions follow that image's generation.
    let later = mark(1000, 10);
    let bound = 1000 + room(length);
    for (number, counted) in [(bound, true), (bound + 1, false), (1001, true)] {
        let inside = raw_transaction(number, &[3]);
        let (replayed, same) = with_record_holding(&inside, later, NARROW);
        assert_eq!(same, length);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            damage.later_transactions,
            2 + u64::from(counted),
            "{number}"
        );
        let highest = if counted { number } else { 1000 };
        assert_eq!(replayed.highest_number, highest, "{number}");
    }
    // A mark that does not verify is no base.
    let mut record = vec![0x65, 0x15];
    record.extend_from_slice(&raw_transaction(1001, &[3]));
    let mut transactions = five();
    transactions[2] = transaction(
        7,
        &[Entry::Append {
            sequence_number: 13,
            record: &record,
        }],
    );
    transactions[2][9] ^= 0x10;
    let mut octets = journal(mark(1000, 10), &transactions);
    octets[MARK_OFFSET + 3] ^= 1;
    let (_, replayed) = lenient(&octets, Some(start()), NARROW);
    assert_eq!(replayed.mark, MarkState::Bad);
    assert_eq!(replayed.highest_number, 9);

    // At the top of the range the bound stops there and nothing wraps.
    let top = image(u64::MAX - 2, 10, 8, 3);
    let transactions = vec![
        transaction(u64::MAX - 1, &[append(11)]),
        {
            let mut damaged = transaction(u64::MAX, &[append(12)]);
            damaged[9] ^= 0x10;
            damaged
        },
        raw_transaction(u64::MAX, &[3]),
    ];
    let octets = journal(mark(u64::MAX - 2, 10), &transactions);
    let (applied, replayed) = lenient(&octets, Some(top), NARROW);
    assert_eq!(applied.len(), 1);
    assert_eq!(replayed.damage.unwrap().later_transactions, 1);
    assert_eq!(replayed.highest_number, u64::MAX);
}

/// [`five`] with the last transaction's checksum broken, then `after`.
fn torn_in_the_body(after: &[u8]) -> (Vec<u8>, usize) {
    let mut transactions = five();
    let last = transactions[4].len() - 1;
    transactions[4][last] ^= 1;
    let mut octets = journal(mark(4, 10), &transactions);
    octets.extend_from_slice(after);
    (octets, offset_of(&transactions, 4))
}

#[test]
fn a_last_transaction_whose_checksum_fails_with_nothing_after_it_is_a_torn_tail() {
    // The file was lengthened and the power went before the data: the
    // header says how long, the octets are there, the checksum fails.
    for after in [&[][..], &[0; 1], &[0; 700], &[0xff; 1], &[0xff; 700]] {
        let (octets, cut) = torn_in_the_body(after);
        let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
        assert_eq!(applied.len(), 4);
        assert_eq!(
            (replayed.tail, replayed.consumed, replayed.damage),
            (Tail::TornWrite, cut, None),
            "{} octets after",
            after.len()
        );
        // No number is skipped: no record and no transaction number.
        assert_eq!(
            (replayed.total_record_count, replayed.highest_number),
            (14, 8)
        );
        assert_eq!(replayed.skipped(NARROW), 0);
        // The torn record's number is readable, for a log that had
        // promised it.
        assert_eq!(replayed.torn_record_count, 15);
        // A checkpoint does not write an image from it.
        let error = strict(&octets, start(), NARROW, 8, 14).unwrap_err();
        assert!(error.to_string().contains("ends inside a transaction"));
        // Cut where replay says, it is whole.
        assert_eq!(strict(&octets[..cut], start(), NARROW, 8, 14), Ok(4));
    }

    // The same with a body of zeros, as a file system that never wrote
    // any of the data leaves it.
    let mut transactions = five();
    let length = transactions[4].len();
    transactions[4][TRANSACTION_HEADER_LEN..length].fill(0);
    let octets = journal(mark(4, 10), &transactions);
    let (_, replayed) = lenient(&octets, Some(start()), NARROW);
    assert_eq!((replayed.tail, replayed.damage), (Tail::TornWrite, None));
}

#[test]
fn a_transaction_whose_checksum_fails_with_anything_written_after_it_is_damage() {
    let whole = transaction(10, &[append(16)]);
    let mut zeros_then_whole = vec![0; 64];
    zeros_then_whole.extend_from_slice(&whole);
    let mut mixed = vec![0; 8];
    mixed.extend_from_slice(&[0xff; 8]);
    for (after, later) in [
        (&whole[..], 1),
        (&zeros_then_whole[..], 1),
        (&mixed[..], 0),
        (&[0, 0, 1][..], 0),
        (&[0xff, 0xfe][..], 0),
    ] {
        let (octets, cut) = torn_in_the_body(after);
        let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
        assert_eq!(applied.len(), 4);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            (damage.cause, damage.offset, damage.later_transactions),
            (DamageCause::BodyChecksum, cut, later),
            "{after:02x?}"
        );
        assert_eq!((replayed.tail, replayed.consumed), (Tail::Damaged, cut));
    }
}

#[test]
fn finishing_early_reports_only_what_was_handed_out() {
    let transactions = five();
    let octets = journal(mark(4, 10), &transactions);
    for taken in 0..=5usize {
        let mut replay = LenientReplay::new(log(), &octets, Some(start()), NARROW).unwrap();
        for _ in 0..taken {
            assert!(replay.next_transaction().is_some());
        }
        let replayed = replay.finish();
        let done = taken as u64;
        assert_eq!((replayed.applied, replayed.last_number), (done, 4 + done));
        assert_eq!(replayed.replayed_record_count, 10 + done);
        assert_eq!(replayed.consumed, offset_of(&transactions, taken));
        if taken == 5 {
            // Nothing was left: the end is the end, asked for or not.
            assert_eq!((replayed.tail, replayed.damage), (Tail::Clean, None));
            continue;
        }
        // The rest is in the file and was not applied: it is refused, so
        // the store keeps it aside and no number of it is used again.
        assert_eq!(replayed.tail, Tail::Damaged);
        assert_eq!(
            replayed.damage,
            Some(Damage {
                cause: DamageCause::Unread,
                offset: replayed.consumed,
                later_transactions: 5 - done,
            })
        );
        assert_eq!(
            (replayed.total_record_count, replayed.highest_number),
            (15, 9)
        );

        // A checkpoint that stops early has not replayed the journal,
        // even if it names the numbers it stopped at.
        let mut replay = StrictReplay::new(log(), &octets, start(), NARROW).unwrap();
        for _ in 0..taken {
            assert!(replay.next_transaction().is_some());
        }
        let error = replay.finish(4 + done, 10 + done).unwrap_err();
        assert!(error.to_string().contains("ended before"), "{error}");
    }

    // Stopping where the journal stops anyway is no refusal: the tail is
    // what the octets say.
    let mut torn = octets.clone();
    torn.extend_from_slice(&[0, 0, 0, 9]);
    let mut replay = LenientReplay::new(log(), &torn, Some(start()), NARROW).unwrap();
    for _ in 0..5 {
        assert!(replay.next_transaction().is_some());
    }
    let replayed = replay.finish();
    assert_eq!((replayed.tail, replayed.damage), (Tail::Torn, None));

    // Transactions the image holds are stepped over on the way to the
    // one left unread.
    let folded = image(6, 12, 8, 3);
    let replay = LenientReplay::new(log(), &octets, Some(folded), NARROW).unwrap();
    let replayed = replay.finish();
    assert_eq!((replayed.applied, replayed.folded), (0, 2));
    assert_eq!(replayed.last_number, 6);
    assert_eq!(replayed.consumed, offset_of(&transactions, 2));
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::Unread);
}

#[test]
fn a_refusal_after_the_walk_ended_takes_nothing_back() {
    // At damage: the cause stays the journal's own.
    let mut transactions = five();
    let last = transactions[2].len() - 1;
    transactions[2][last] ^= 1;
    let octets = journal(mark(4, 10), &transactions);
    let (_, plain) = lenient(&octets, Some(start()), NARROW);
    assert_eq!(plain.damage.unwrap().cause, DamageCause::BodyChecksum);
    let mut replay = LenientReplay::new(log(), &octets, Some(start()), NARROW).unwrap();
    while replay.next_transaction().is_some() {}
    replay.refuse("too late");
    assert_eq!(replay.finish(), plain);
    assert_eq!((plain.applied, plain.last_number), (2, 6));

    // At a clean end: both transactions stay applied, and it is no
    // damage.
    let octets = journal(mark(4, 10), &five());
    let (_, plain) = lenient(&octets, Some(start()), NARROW);
    let mut replay = LenientReplay::new(log(), &octets, Some(start()), NARROW).unwrap();
    while replay.next_transaction().is_some() {}
    replay.refuse("too late");
    let replayed = replay.finish();
    assert_eq!(replayed, plain);
    assert_eq!((replayed.applied, replayed.damage), (5, None));

    // The same for a checkpoint.
    let mut replay = StrictReplay::new(log(), &octets, start(), NARROW).unwrap();
    while replay.next_transaction().is_some() {}
    replay.refuse("too late");
    assert_eq!(replay.finish(9, 15), Ok(()));

    // Only the transaction just handed out can be refused, and once.
    let mut replay = LenientReplay::new(log(), &octets, Some(start()), NARROW).unwrap();
    assert!(replay.next_transaction().is_some());
    assert!(replay.next_transaction().is_some());
    replay.refuse("the second");
    replay.refuse("and no further back");
    let replayed = replay.finish();
    assert_eq!((replayed.applied, replayed.last_number), (1, 5));
    assert_eq!(
        replayed.damage.unwrap().cause,
        DamageCause::Refused("the second")
    );
}

/// [`five`] with its last transaction replaced by `last` as it stands,
/// then `after`: the outcome, with where the last one starts and how many
/// record numbers the journal's octets could hold.
fn ending_in(last: &[u8], after: &[u8]) -> (Replayed, usize, u64) {
    let mut transactions = five();
    transactions[4] = last.to_vec();
    let mut octets = journal(mark(4, 10), &transactions);
    octets.extend_from_slice(after);
    let (applied, replayed) = lenient(&octets, Some(start()), NARROW);
    assert_eq!(applied.len(), 4);
    assert_eq!(replayed.replayed_record_count, 14);
    assert!(strict(&octets, start(), NARROW, 8, 14).is_err());
    let reach = (octets.len() - TRANSACTIONS_OFFSET) as u64 / 13;
    (replayed, offset_of(&transactions, 4), reach)
}

#[test]
fn a_last_header_that_fails_with_nothing_written_after_it_is_a_torn_write() {
    // A header of which only some octets reached the file, in space the
    // file system had added: not a header, not all zero, nothing after.
    let mut header = five()[4][..TRANSACTION_HEADER_LEN].to_vec();
    header[14] = 0;
    header[15] = 0;
    for fill in [0u8, 0xff] {
        for after in [0usize, 1, 23, 700] {
            let (replayed, cut, _) = ending_in(&header, &vec![fill; after]);
            assert_eq!(
                (replayed.tail, replayed.consumed, replayed.damage),
                (Tail::TornWrite, cut, None),
                "{after} of {fill:#04x}"
            );
            // Nothing to read a count from, and no number skipped.
            assert_eq!(
                (replayed.torn_record_count, replayed.total_record_count),
                (14, 14)
            );
            assert_eq!(replayed.highest_number, 8);
        }
    }
    // Sixteen octets are a header's worth; one fewer is the short tail it
    // always was.
    let (replayed, _, _) = ending_in(&header[..15], &[]);
    assert_eq!((replayed.tail, replayed.damage), (Tail::Torn, None));
    // A whole header that verifies, its body never written: short.
    let (replayed, _, _) = ending_in(&five()[4][..TRANSACTION_HEADER_LEN], &[0; 4]);
    assert_eq!((replayed.tail, replayed.damage), (Tail::Torn, None));
}

#[test]
fn a_header_that_fails_with_anything_written_after_it_is_damage() {
    let mut header = five()[4][..TRANSACTION_HEADER_LEN].to_vec();
    header[14] = 0;
    header[15] = 0;
    let whole = transaction(10, &[append(16)]);
    let mut zeros_then_whole = vec![0; 64];
    zeros_then_whole.extend_from_slice(&whole);
    for (after, later) in [
        (&[1][..], 0),
        (&[0, 0xff][..], 0),
        (&[0xff, 0][..], 0),
        (&[0, 0, 0, 0, 0, 0, 0, 0x80][..], 0),
        // No search is asked whether anything later verifies: it is
        // damage because octets were written, and the search then counts.
        (&whole[..], 1),
        (&zeros_then_whole[..], 1),
    ] {
        let (replayed, cut, _) = ending_in(&header, after);
        let damage = replayed.damage.unwrap();
        assert_eq!(
            (damage.cause, damage.offset, damage.later_transactions),
            (DamageCause::HeaderChecksum, cut, later),
            "{after:02x?}"
        );
        assert_eq!((replayed.tail, replayed.consumed), (Tail::Damaged, cut));
        assert_eq!(replayed.torn_record_count, 14);
    }
    // The transaction's own body after its damaged header is real data.
    let mut last = five()[4].clone();
    last[9] ^= 0x10;
    let (replayed, _, _) = ending_in(&last, &[]);
    assert_eq!(replayed.damage.unwrap().cause, DamageCause::HeaderChecksum);
}

/// A transaction numbered 9 with `body`, its whole checksum wrong.
fn torn(body: &[u8]) -> Vec<u8> {
    let mut octets = raw_transaction(9, body);
    let last = octets.len() - 1;
    octets[last] ^= 0x55;
    octets
}

/// An Append's octets by hand, with a two-octet record.
fn append_octets(sequence_number: u64) -> Vec<u8> {
    let mut octets = vec![1];
    octets.extend_from_slice(&sequence_number.to_be_bytes());
    octets.extend_from_slice(&[0, 0, 0, 2, 0x0e, 0x0f]);
    octets
}

#[test]
fn a_torn_body_says_how_far_its_readable_entries_had_counted() {
    let torn_count = |body: &[u8]| {
        let (replayed, _, reach) = ending_in(&torn(body), &[]);
        assert_eq!((replayed.tail, replayed.damage), (Tail::TornWrite, None));
        // Read, never applied: the count to go on from does not move.
        assert_eq!(replayed.total_record_count, 14);
        (replayed.torn_record_count, reach)
    };
    // One octet of the record flipped: the entry still reads.
    let mut body = append_octets(15);
    body[14] ^= 1;
    assert_eq!(torn_count(&body).0, 15);

    // Two records and a state, then octets that are no entry: what reads
    // before them counts.
    let mut body = append_octets(15);
    body.extend_from_slice(&append_octets(16));
    let whole = body.len();
    body.extend_from_slice(&append_octets(17));
    body[whole] = 9;
    assert_eq!(torn_count(&body).0, 16);

    // Unreadable from its first entry: the count as it was.
    assert_eq!(torn_count(&[9, 1, 2, 3]).0, 14);
    let mut cut_short = append_octets(15);
    cut_short.truncate(11);
    assert_eq!(torn_count(&cut_short).0, 14);
    // An entry with no number moves nothing.
    assert_eq!(torn_count(&[3]).0, 14);

    // A number further on than the journal's octets could hold records is
    // not believed; one at that distance is.
    let (_, reach) = torn_count(&append_octets(15));
    assert_eq!(torn_count(&append_octets(14 + reach)), (14 + reach, reach));
    assert_eq!(torn_count(&append_octets(14 + reach + 1)).0, 14);
    assert_eq!(torn_count(&append_octets(u64::from(u32::MAX))).0, 14);
    // Behind the count is almost a whole cycle forward: not believed.
    assert_eq!(torn_count(&append_octets(13)).0, 14);
    // The furthest within reach wins, wherever it stands.
    let mut body = append_octets(1 << 40);
    body.extend_from_slice(&append_octets(16));
    body.extend_from_slice(&append_octets(15));
    assert_eq!(torn_count(&body).0, 16);
}
