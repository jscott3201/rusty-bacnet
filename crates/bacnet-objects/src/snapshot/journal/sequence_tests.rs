//! The numbers at the ends of their cycles: record numbers round 2^32 - 1
//! and 2^64 - 1 in an Append, a Replace and the skip past damage, and
//! transaction numbers at the largest.

use super::tests::{append, image, journal, lenient, mark, raw_transaction, strict, transaction};
use super::*;

const NARROW: SequenceCycle = SequenceCycle::Unsigned32;
const WIDE: SequenceCycle = SequenceCycle::Unsigned64;

fn numbers(applied: &super::tests::Applied<'_>) -> Vec<u64> {
    applied.iter().map(|(number, _)| *number).collect()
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

        // Neither 0 nor a number past the newest names a record. (One
        // pushed out is the caller's to refuse: the counts cannot tell
        // which numbers a log that skipped some still holds.)
        for gone in [0u64, 3] {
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
