//! What `log_journal_restore` checks: the replay of a log journal
//! (`bacnet_objects::snapshot::journal`, #2921) from any octets.
//!
//! An input is six octets of setup and then the journal:
//!
//! | Octet | Meaning |
//! | --- | --- |
//! | 0 | flags. Bit 0: the Audit Log's 64-bit record numbers, else 32-bit. Bit 1: an image was loaded. Bit 2: the image's Total_Record_Count is octet 2 back from the end of the cycle, else octet 2 itself. Bit 3: give the header its checksum. Bit 4: give the mark its checksum. Bit 5: give each transaction that fits the file its two checksums. Bit 6: also refuse the transaction octet 5 counts to |
//! | 1 | the image's generation |
//! | 2 | its Total_Record_Count (see bit 2) |
//! | 3 | its Buffer_Size |
//! | 4 | how many records it holds |
//! | 5 | which transaction to refuse (see bit 6) |
//!
//! The checksums the flags ask for are written over the journal's own, so
//! mutations reach the replay rules behind them; without the flags the
//! octets are replayed as they are.
//!
//! The oracle, for the object [`object`]:
//!
//! - nothing panics, and nothing is allocated for the replay itself;
//! - a journal is refused outright only as another object's or another
//!   version's, and the strict replay refuses it the same way;
//! - the consumed length a lenient replay reports is never past the
//!   input, and each transaction it hands out lies inside the octets
//!   consumed, follows the one before, numbers one above it, and builds
//!   again to the very octets it was read from;
//! - the outcome holds together: damage wherever the walk stopped for
//!   cause, the highest number at or above the last applied, the count to
//!   go on from equal to the replayed one unless there is damage;
//! - a journal built again from what was handed out (the header, the
//!   mark if it verified, those transactions) replays to the same
//!   transactions, numbers and count, and ends clean;
//! - the strict replay accepts the input exactly when the lenient replay
//!   took all of it with no damage, no torn tail and nothing stepped
//!   over, under the image's own mark, and then hands out the same
//!   transactions;
//! - refusing a transaction ends the walk before it, as damage, with that
//!   transaction counted among those that still verify.

use bacnet_objects::snapshot::journal::{
    DamageCause, Entry, HEADER_LEN, Head, Image, LenientReplay, MARK_LEN, MARK_OFFSET, Mark,
    MarkState, Replayed, SequenceCycle, StrictReplay, TRANSACTION_HEADER_LEN, TRANSACTIONS_OFFSET,
    Tail, TransactionBuilder, header,
};
use bacnet_types::enums::ObjectType;
use bacnet_types::error::PersistenceErrorKind;
use bacnet_types::primitives::ObjectIdentifier;

use crate::crc32;

/// The octets of setup before the journal.
pub const SETUP_LEN: usize = 6;

pub const WIDE: u8 = 1 << 0;
pub const IMAGE: u8 = 1 << 1;
pub const NEAR_END: u8 = 1 << 2;
pub const SEAL_HEADER: u8 = 1 << 3;
pub const SEAL_MARK: u8 = 1 << 4;
pub const SEAL_TRANSACTIONS: u8 = 1 << 5;
pub const REFUSE: u8 = 1 << 6;

/// The log every input's journal is replayed for.
pub fn object() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::TREND_LOG, 1).expect("a Trend Log")
}

/// What an input asks for.
struct Setup {
    cycle: SequenceCycle,
    image: Option<Image>,
    refuse_at: Option<usize>,
    journal: Vec<u8>,
}

fn parse(input: &[u8]) -> Setup {
    let mut setup = [0u8; SETUP_LEN];
    let taken = input.len().min(SETUP_LEN);
    setup[..taken].copy_from_slice(&input[..taken]);
    let [flags, generation, count, buffer_size, held, refuse_at] = setup;
    let cycle = if flags & WIDE != 0 {
        SequenceCycle::Unsigned64
    } else {
        SequenceCycle::Unsigned32
    };
    let total_record_count = if flags & NEAR_END != 0 {
        cycle.last() - u64::from(count)
    } else {
        u64::from(count)
    };
    let mut journal = input[taken..].to_vec();
    seal(&mut journal, flags);
    Setup {
        cycle,
        image: (flags & IMAGE != 0).then_some(Image {
            generation: u64::from(generation),
            total_record_count,
            buffer_size: u32::from(buffer_size),
            held: u32::from(held),
        }),
        refuse_at: (flags & REFUSE != 0).then_some(usize::from(refuse_at)),
        journal,
    }
}

/// Write the checksums `flags` ask for over `journal`'s own.
fn seal(journal: &mut [u8], flags: u8) {
    if flags & SEAL_HEADER != 0 && journal.len() >= HEADER_LEN {
        let checksum = crc32(&journal[..HEADER_LEN - 4]);
        journal[HEADER_LEN - 4..HEADER_LEN].copy_from_slice(&checksum.to_be_bytes());
    }
    if flags & SEAL_MARK != 0 && journal.len() >= MARK_OFFSET + MARK_LEN {
        let checksum = crc32(&journal[MARK_OFFSET..MARK_OFFSET + 16]);
        journal[MARK_OFFSET + 16..MARK_OFFSET + 20].copy_from_slice(&checksum.to_be_bytes());
    }
    if flags & SEAL_TRANSACTIONS == 0 {
        return;
    }
    let mut at = TRANSACTIONS_OFFSET;
    while journal.len().saturating_sub(at) >= TRANSACTION_HEADER_LEN {
        let checksum = crc32(&journal[at..at + 12]);
        journal[at + 12..at + 16].copy_from_slice(&checksum.to_be_bytes());
        let length = u32::from_be_bytes(journal[at..at + 4].try_into().expect("four octets"));
        let Some(end) = usize::try_from(length)
            .ok()
            .and_then(|length| at.checked_add(TRANSACTION_HEADER_LEN + length))
            .filter(|end| end + 4 <= journal.len())
        else {
            return;
        };
        let checksum = crc32(&journal[at..end]);
        journal[end..end + 4].copy_from_slice(&checksum.to_be_bytes());
        at = end + 4;
    }
}

/// One transaction as handed out: its number, where it lay and its
/// entries.
#[derive(Debug, PartialEq)]
struct Handed<'a> {
    number: u64,
    offset: usize,
    length: usize,
    entries: Vec<Entry<'a>>,
}

/// Run a lenient replay of `journal` to its end, refusing the transaction
/// at index `refuse_at` if it gets that far.
fn lenient<'a>(
    journal: &'a [u8],
    setup: &Setup,
    refuse_at: Option<usize>,
) -> Option<(Vec<Handed<'a>>, Replayed)> {
    let mut replay = match LenientReplay::new(object(), journal, setup.image, setup.cycle) {
        Ok(replay) => replay,
        Err(error) => {
            assert!(
                matches!(
                    error.kind(),
                    PersistenceErrorKind::UnknownVersion(_) | PersistenceErrorKind::OtherObject
                ),
                "a journal was refused as {error}"
            );
            return None;
        }
    };
    let mut handed = Vec::new();
    while let Some(transaction) = replay.next_transaction() {
        if refuse_at == Some(handed.len()) {
            replay.refuse("refused by the harness");
            assert_eq!(replay.next_transaction(), None, "a refusal ends the walk");
            break;
        }
        handed.push(Handed {
            number: transaction.number(),
            offset: transaction.offset(),
            length: transaction.encoded_len(),
            entries: transaction.entries().collect(),
        });
    }
    Some((handed, replay.finish()))
}

/// The octets of `handed`, built again.
fn rebuild(handed: &Handed<'_>) -> Vec<u8> {
    let mut builder = TransactionBuilder::new(handed.number);
    for entry in &handed.entries {
        builder
            .push(entry)
            .expect("an entry replay handed out builds again");
    }
    builder
        .finish()
        .expect("a transaction replay handed out builds again")
}

/// Check what one lenient replay handed out and reported against the
/// journal it read.
fn check_outcome(journal: &[u8], setup: &Setup, handed: &[Handed<'_>], replayed: &Replayed) {
    assert!(
        replayed.consumed <= journal.len(),
        "consumed past the input"
    );
    assert_eq!(replayed.applied, handed.len() as u64);
    let generation = setup.image.map_or(0, |image| image.generation);
    let mut number = generation;
    let mut end = TRANSACTIONS_OFFSET;
    for transaction in handed {
        assert!(setup.image.is_some(), "replayed without an image");
        assert_eq!(Some(transaction.number), number.checked_add(1));
        number = transaction.number;
        assert!(transaction.offset >= end, "transactions overlap");
        end = transaction.offset + transaction.length;
        assert!(end <= replayed.consumed, "a transaction past the cut");
        assert!(!transaction.entries.is_empty(), "a transaction of no entry");
        assert_eq!(
            rebuild(transaction)[..],
            journal[transaction.offset..end],
            "transaction {} does not build again to its octets",
            transaction.number
        );
    }
    assert_eq!(replayed.last_number, number);
    assert!(replayed.highest_number >= replayed.last_number);
    assert_eq!(
        replayed.tail == Tail::Damaged,
        replayed.damage.is_some_and(|damage| !matches!(
            damage.cause,
            DamageCause::MarkChecksum | DamageCause::MarkAhead
        ) && !(damage.cause == DamageCause::NoImage
            && damage.offset == MARK_OFFSET)),
        "{replayed:?}"
    );
    if replayed.damage.is_none() {
        assert_eq!(replayed.total_record_count, replayed.replayed_record_count);
        assert_eq!(
            replayed.highest_number,
            replayed.last_number.max(generation)
        );
    }
    if replayed.head == Head::Blank {
        assert_eq!((replayed.consumed, replayed.applied), (0, 0));
        assert_eq!((replayed.tail, replayed.damage), (Tail::Clean, None));
    }
    // The count moves forward only: to the mark's, or no further than the
    // journal's octets could hold records.
    let skipped = replayed.skipped(setup.cycle);
    let reach = (journal.len() / 13) as u64;
    let from_mark = matches!(replayed.mark, MarkState::At(mark)
        if setup.cycle.distance(mark.total_record_count, replayed.total_record_count) <= reach);
    assert!(skipped <= reach || from_mark, "{replayed:?}");
}

/// Replay the journal `input` holds, and hold the replay to the module's
/// oracle.
pub fn check(input: &[u8]) {
    let setup = parse(input);
    let journal = &setup.journal[..];
    let Some((handed, replayed)) = lenient(journal, &setup, None) else {
        if let Some(image) = setup.image {
            let lenient = LenientReplay::new(object(), journal, setup.image, setup.cycle)
                .expect_err("refused a moment ago");
            let strict = StrictReplay::new(object(), journal, image, setup.cycle)
                .expect_err("the strict replay took a journal the lenient one refused");
            assert_eq!(lenient.kind(), strict.kind());
        }
        return;
    };
    check_outcome(journal, &setup, &handed, &replayed);

    // What was handed out, as a journal of its own.
    let mut rebuilt = header(object()).to_vec();
    match replayed.mark {
        MarkState::At(mark) => rebuilt.extend_from_slice(&mark.encode().expect("a read mark")),
        MarkState::Zero | MarkState::Bad => rebuilt.extend_from_slice(&[0; MARK_LEN]),
    }
    for transaction in &handed {
        rebuilt.extend_from_slice(&rebuild(transaction));
    }
    let (again, sound) = lenient(&rebuilt, &setup, None).expect("this object's journal");
    check_outcome(&rebuilt, &setup, &again, &sound);
    assert_eq!(again.len(), handed.len());
    for (again, handed) in again.iter().zip(&handed) {
        assert_eq!(
            (again.number, &again.entries),
            (handed.number, &handed.entries)
        );
    }
    assert_eq!((sound.tail, sound.consumed), (Tail::Clean, rebuilt.len()));
    assert_eq!(sound.last_number, replayed.last_number);
    assert_eq!(sound.replayed_record_count, replayed.replayed_record_count);
    assert_eq!(sound.folded, 0);

    if let Some(image) = setup.image {
        let of_image = MarkState::At(Mark {
            generation: image.generation,
            total_record_count: image.total_record_count,
        });
        let whole = replayed.head == Head::Written
            && replayed.damage.is_none()
            && replayed.tail == Tail::Clean
            && replayed.folded == 0
            && replayed.mark == of_image;
        for (octets, expected, handed) in [
            (journal, whole, &handed),
            (&rebuilt[..], replayed.mark == of_image, &again),
        ] {
            let mut strict = StrictReplay::new(object(), octets, image, setup.cycle)
                .expect("this object's journal");
            let mut taken = Vec::new();
            while let Some(transaction) = strict.next_transaction() {
                taken.push(transaction.number());
            }
            let result = strict.finish(replayed.last_number, replayed.replayed_record_count);
            assert_eq!(
                result.is_ok(),
                expected,
                "strict: {result:?} after {replayed:?}"
            );
            if expected {
                let numbers: Vec<u64> = handed.iter().map(|handed| handed.number).collect();
                assert_eq!(taken, numbers);
                // One number or one record off is refused.
                for (number, count) in [
                    (
                        replayed.last_number.wrapping_add(1),
                        replayed.replayed_record_count,
                    ),
                    (
                        replayed.last_number,
                        replayed.replayed_record_count.wrapping_add(1),
                    ),
                ] {
                    let mut strict = StrictReplay::new(object(), octets, image, setup.cycle)
                        .expect("this object's journal");
                    while strict.next_transaction().is_some() {}
                    assert!(strict.finish(number, count).is_err());
                }
            }
        }
    }

    if let Some(refuse_at) = setup.refuse_at.filter(|at| *at < handed.len()) {
        let (kept, refused) = lenient(journal, &setup, Some(refuse_at)).expect("as before");
        check_outcome(journal, &setup, &kept, &refused);
        assert_eq!(kept[..], handed[..refuse_at]);
        let damage = refused.damage.expect("a refusal is damage");
        assert_eq!(damage.cause, DamageCause::Refused("refused by the harness"));
        assert_eq!(damage.offset, handed[refuse_at].offset);
        assert_eq!(refused.consumed, damage.offset);
        assert!(damage.later_transactions >= 1);
        assert!(refused.highest_number >= handed[refuse_at].number);
    }
}

#[cfg(test)]
mod seeds;
