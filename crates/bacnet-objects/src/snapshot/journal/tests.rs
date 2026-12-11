//! The journal's octets: its layout against hand-built octets, what the
//! builder refuses, and the sequence cycle. The helpers here build
//! journals for the replay tests too.

use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;

use super::*;
use crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES;
use crate::snapshot::PersistenceErrorKind;

pub(super) fn log() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 1).unwrap()
}

/// One transaction's octets.
pub(super) fn transaction(number: u64, entries: &[Entry<'_>]) -> Vec<u8> {
    let mut builder = TransactionBuilder::new(number);
    for entry in entries {
        builder.push(entry).unwrap();
    }
    builder.finish().unwrap()
}

/// A journal for [`log`]: its header, `mark` (zero for `None`) and
/// `transactions` end to end.
pub(super) fn journal(mark: Option<Mark>, transactions: &[Vec<u8>]) -> Vec<u8> {
    let mut journal = new_journal(log()).to_vec();
    if let Some(mark) = mark {
        journal[MARK_OFFSET..].copy_from_slice(&mark.encode().unwrap());
    }
    for transaction in transactions {
        journal.extend_from_slice(transaction);
    }
    journal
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

pub(super) fn mark(generation: u64, total_record_count: u64) -> Option<Mark> {
    Some(Mark {
        generation,
        total_record_count,
    })
}

pub(super) fn image(
    generation: u64,
    total_record_count: u64,
    buffer_size: u32,
    held: u32,
) -> Image {
    Image {
        generation,
        total_record_count,
        buffer_size,
        held,
    }
}

pub(super) fn append(sequence_number: u64) -> Entry<'static> {
    Entry::Append {
        sequence_number,
        record: &[0x0e, 0x0f],
    }
}

/// What a replay handed out: each transaction's number and entries.
pub(super) type Applied<'a> = Vec<(u64, Vec<Entry<'a>>)>;

/// A lenient replay of `journal` run to its end.
pub(super) fn lenient<'a>(
    journal: &'a [u8],
    image: Option<Image>,
    cycle: SequenceCycle,
) -> (Applied<'a>, Replayed) {
    let mut replay = LenientReplay::new(log(), journal, image, cycle).unwrap();
    let mut applied = Vec::new();
    while let Some(transaction) = replay.next_transaction() {
        applied.push((transaction.number(), transaction.entries().collect()));
    }
    (applied, replay.finish())
}

/// A strict replay of `journal` run to its end.
pub(super) fn strict(
    journal: &[u8],
    image: Image,
    cycle: SequenceCycle,
    last_number: u64,
    total_record_count: u64,
) -> Result<u64, PersistenceError> {
    let mut replay = StrictReplay::new(log(), journal, image, cycle).unwrap();
    let mut applied = 0;
    while replay.next_transaction().is_some() {
        applied += 1;
    }
    replay
        .finish(last_number, total_record_count)
        .map(|()| applied)
}

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .bytes()
        .filter(|octet| !octet.is_ascii_whitespace())
        .map(|digit| (digit as char).to_digit(16).unwrap() as u8)
        .collect();
    digits
        .chunks(2)
        .map(|pair| pair[0] << 4 | pair[1])
        .collect()
}

/// The CRC-32 of the octets were computed outside this crate (zlib's).
const HEADER: &str = "52424c4f474a3031 0001 05000001 7b6cc480";
const MARK: &str = "0000000000000007 000000000000012c a3197b3e 00000000";
const TRANSACTION_HEADER: &str = "00000057 0000000000000008 633d62e2";
const BODY: &str = "
    01 000000000000012d 00000002 0e0f
    02 000000000000012c 00000001 aa
    03
    04 00000064 03 000000000000012d 000000000000000a 0000000000000014 00000005
    05 00000003 010203
    06 0000018bcfe56800 00000002 6b31";
const TRAILER: &str = "cb7d6cb2";

fn hand_built_entries() -> [Entry<'static>; 6] {
    [
        Entry::Append {
            sequence_number: 301,
            record: &[0x0e, 0x0f],
        },
        Entry::Replace {
            sequence_number: 300,
            record: &[0xaa],
        },
        Entry::Purge,
        Entry::State(LogState {
            buffer_size: 100,
            log_enable: true,
            stop_when_full: true,
            total_record_count: 301,
            last_notify_record: 10,
            records_since_notification_from: 20,
            notification_threshold: 5,
        }),
        Entry::Settings(&[1, 2, 3]),
        Entry::Receipt {
            completed_at_unix_millis: 1_700_000_000_000,
            key: b"k1",
        },
    ]
}

#[test]
fn the_layout_is_fixed() {
    assert_eq!(HEADER_LEN, 18);
    assert_eq!((MARK_OFFSET, MARK_LEN), (18, 24));
    assert_eq!(TRANSACTIONS_OFFSET, 42);
    assert_eq!(TRANSACTION_HEADER_LEN + TRANSACTION_TRAILER_LEN, 20);
    assert_eq!(MAX_BODY_LEN + 20, MAX_TRANSACTION_LEN);
    assert_eq!(ZERO_MARK, [0; 24]);
}

#[test]
fn the_encoders_write_the_hand_built_octets() {
    assert_eq!(header(log()).to_vec(), hex(HEADER));
    assert_eq!(mark(7, 300).unwrap().encode().unwrap().to_vec(), hex(MARK));
    let mut first_open = hex(HEADER);
    first_open.extend_from_slice(&[0; 24]);
    assert_eq!(new_journal(log()).to_vec(), first_open);

    let mut expected = hex(TRANSACTION_HEADER);
    expected.extend(hex(BODY));
    expected.extend(hex(TRAILER));
    assert_eq!(transaction(8, &hand_built_entries()), expected);
    // An Append of one record is the record and 33 octets of framing.
    assert_eq!(transaction(8, &[append(301)]).len(), 2 + 33);
}

#[test]
fn replay_reads_the_hand_built_octets() {
    let mut octets = hex(HEADER);
    octets.extend(hex(MARK));
    octets.extend(hex(TRANSACTION_HEADER));
    octets.extend(hex(BODY));
    octets.extend(hex(TRAILER));
    let (applied, replayed) = lenient(
        &octets,
        Some(image(7, 300, 100, 5)),
        SequenceCycle::Unsigned32,
    );
    assert_eq!(applied, vec![(8, hand_built_entries().to_vec())]);
    assert_eq!(replayed.mark, MarkState::At(mark(7, 300).unwrap()));
    assert_eq!((replayed.head, replayed.tail), (Head::Written, Tail::Clean));
    assert_eq!(replayed.consumed, octets.len());
    assert_eq!(
        (replayed.last_number, replayed.total_record_count),
        (8, 301)
    );
    assert_eq!(replayed.damage, None);
    assert_eq!(
        strict(
            &octets,
            image(7, 300, 100, 5),
            SequenceCycle::Unsigned32,
            8,
            301
        ),
        Ok(1)
    );
}

#[test]
fn a_builder_writes_after_what_its_buffer_holds() {
    let first = transaction(2, &[append(1)]);
    let mut builder = TransactionBuilder::after(first.clone(), 3);
    builder.push(&append(2)).unwrap();
    let both = builder.finish().unwrap();
    assert_eq!(both[..first.len()], first[..]);
    assert_eq!(both[first.len()..], transaction(3, &[append(2)])[..]);
}

fn refusal(result: Result<impl core::fmt::Debug, PersistenceError>) -> PersistenceErrorKind {
    result.unwrap_err().kind()
}

#[test]
fn the_builder_refuses_what_the_format_cannot_keep() {
    use PersistenceErrorKind::RefusedOnEncode;
    assert_eq!(
        refusal(TransactionBuilder::new(2).finish()),
        RefusedOnEncode
    );
    let mut numbered_zero = TransactionBuilder::new(0);
    numbered_zero.push(&Entry::Purge).unwrap();
    assert_eq!(refusal(numbered_zero.finish()), RefusedOnEncode);
    assert_eq!(refusal(mark(0, 5).unwrap().encode()), RefusedOnEncode);

    let too_long = vec![0u8; MAX_RECORD_LEN + 1];
    let long_key = vec![1u8; MAX_AUDIT_RECEIPT_KEY_BYTES + 1];
    let refused: [Entry<'_>; 7] = [
        append(0),
        Entry::Replace {
            sequence_number: 0,
            record: &[1],
        },
        Entry::Append {
            sequence_number: 1,
            record: &too_long,
        },
        Entry::Replace {
            sequence_number: 1,
            record: &too_long,
        },
        Entry::Settings(&too_long),
        Entry::Receipt {
            completed_at_unix_millis: 1,
            key: &[],
        },
        Entry::Receipt {
            completed_at_unix_millis: 1,
            key: &long_key,
        },
    ];
    for entry in &refused {
        let mut builder = TransactionBuilder::new(2);
        assert_eq!(refusal(builder.push(entry)), RefusedOnEncode, "{entry:?}");
        // Nothing of a refused entry was written.
        builder.push(&Entry::Purge).unwrap();
        assert_eq!(builder.finish().unwrap(), transaction(2, &[Entry::Purge]));
    }
}

#[test]
fn the_builder_keeps_a_transaction_under_the_cap() {
    let record = vec![0u8; MAX_RECORD_LEN];
    let at_cap = Entry::Append {
        sequence_number: 1,
        record: &record,
    };
    let mut builder = TransactionBuilder::new(2);
    for _ in 0..3 {
        builder.push(&at_cap).unwrap();
    }
    assert_eq!(
        refusal(builder.push(&at_cap)),
        PersistenceErrorKind::RefusedOnEncode
    );
    // Filled to the last octet, it still verifies.
    let room = MAX_BODY_LEN - 3 * (13 + MAX_RECORD_LEN) - 13;
    builder
        .push(&Entry::Append {
            sequence_number: 1,
            record: &record[..room],
        })
        .unwrap();
    assert_eq!(
        refusal(builder.push(&Entry::Purge)),
        PersistenceErrorKind::RefusedOnEncode
    );
    let octets = builder.finish().unwrap();
    assert_eq!(octets.len(), MAX_TRANSACTION_LEN);
    assert!(matches!(
        frame::read_transaction(&octets),
        frame::Framed::Whole { number: 2, length, .. } if length == MAX_TRANSACTION_LEN
    ));
}

#[test]
fn every_entry_kind_reads_back_as_written() {
    let entries = hand_built_entries();
    let octets = transaction(9, &entries);
    let body = &octets[TRANSACTION_HEADER_LEN..octets.len() - TRANSACTION_TRAILER_LEN];
    assert_eq!(Entries::new(body).collect::<Vec<_>>(), entries.to_vec());
    // An empty record and the longest key are kept too.
    let key = vec![7u8; MAX_AUDIT_RECEIPT_KEY_BYTES];
    let edge = [
        Entry::Append {
            sequence_number: u64::MAX,
            record: &[],
        },
        Entry::Settings(&[]),
        Entry::Receipt {
            completed_at_unix_millis: u64::MAX,
            key: &key,
        },
        Entry::State(LogState::default()),
    ];
    let octets = transaction(9, &edge);
    let body = &octets[TRANSACTION_HEADER_LEN..octets.len() - TRANSACTION_TRAILER_LEN];
    assert_eq!(Entries::new(body).collect::<Vec<_>>(), edge.to_vec());
}

#[test]
fn the_cycle_runs_from_1_to_its_last_number_and_round() {
    for cycle in [SequenceCycle::Unsigned32, SequenceCycle::Unsigned64] {
        let last = cycle.last();
        assert_eq!(cycle.next(0), Some(1));
        assert_eq!(cycle.next(1), Some(2));
        assert_eq!(cycle.next(last - 1), Some(last));
        assert_eq!(cycle.next(last), Some(1));
        assert!(cycle.holds(1) && cycle.holds(last) && !cycle.holds(0));

        assert_eq!(cycle.distance(5, 5), 0);
        assert_eq!(cycle.distance(5, 9), 4);
        assert_eq!(cycle.distance(0, 9), 9);
        // Forward from the last number to 1 is one step, and from 9 back
        // round to 5 all but four of the cycle.
        assert_eq!(cycle.distance(last, 1), 1);
        assert_eq!(cycle.distance(last - 1, 2), 3);
        assert_eq!(cycle.distance(9, 5), last - 4);
        assert_eq!(cycle.distance(1, last), last - 1);
        assert_eq!(cycle.distance(5, 0), 0);
    }
    assert_eq!(SequenceCycle::Unsigned32.last(), u64::from(u32::MAX));
    assert_eq!(SequenceCycle::Unsigned64.last(), u64::MAX);
    let narrow = SequenceCycle::Unsigned32;
    assert_eq!(narrow.next(u64::from(u32::MAX) + 1), None);
    assert!(!narrow.holds(u64::from(u32::MAX) + 1));
    assert_eq!(narrow.distance(1, u64::from(u32::MAX) + 1), 0);
}
