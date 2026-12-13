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
//! - nothing panics;
//! - a replay allocates nothing: a lenient one from its start through
//!   every transaction and entry to its outcome, a strict one up to its
//!   verdict (whose refusal is an error value, which may allocate). The
//!   crate's allocator counts ([`crate::allocations`]);
//! - a journal is refused outright only as another object's or another
//!   version's, and the strict replay refuses it the same way;
//! - the consumed length a lenient replay reports is never past the
//!   input, and each transaction it hands out lies inside the octets
//!   consumed, follows the one before, numbers one above it, and builds
//!   again to the very octets it was read from;
//! - the outcome holds together: damage wherever the walk stopped for
//!   cause, the highest number at or above the last applied and no more
//!   above it, the image's generation or a verified mark's than the
//!   journal's octets could hold transactions (so nothing a record holds
//!   can take it to the end of its range), the count to go on from equal
//!   to the replayed one unless there is damage;
//! - a journal cut where a torn tail of either kind says to replays to
//!   the same transactions and ends clean;
//! - the count read from a torn last body is the replayed count except
//!   after a torn write, and then lies forward of it by no more than the
//!   journal's octets could hold records;
//! - a journal built again from what was handed out (the header, the
//!   mark if it verified, those transactions) replays to the same
//!   transactions, numbers and count, and ends clean;
//! - the strict replay accepts the input exactly when the lenient replay
//!   took all of it with no damage, no torn tail and nothing stepped
//!   over, under the image's own mark, and then hands out the same
//!   transactions;
//! - refusing a transaction ends the walk before it, as damage, with that
//!   transaction counted among those that still verify, and finishing
//!   before that transaction is asked for comes to the same outcome under
//!   its own cause.
//!
//! With the Audit Log's numbers and an image (bits 0 and 1), the journal
//! is also read as the start of an Audit Log that keeps a journal reads
//! it (`snapshot::audit_log::recover`, [`check_audit`]), beside a version
//! 5 image made from the setup: the image's last `held` numbers under
//! clock-change records. That reading has rules of its own, stricter than
//! the walk's, and its own applier:
//!
//! - it is refused exactly when the walk is;
//! - it reads the same octets to the same outcome twice;
//! - what it recovers is a state an image holds: it encodes as version 5
//!   and decodes to itself, and its count is the one to go on from;
//! - with no damage reported, every transaction the walk handed out was
//!   applied: the count is the walk's;
//! - damage the walk found is reported, wherever it lies: there is no
//!   marker and no hole for this log. So is a last transaction torn as
//!   it was written, and a journal with no header;
//! - the count never moves back, and forward by no more than the
//!   journal's octets could hold records, or to the mark's;
//! - but for a journal with no header, which leaves nothing to read a
//!   number from: the count then moves by exactly the most records a
//!   journal beside that image could have held ([`blank_journal_bound`]).
//!
//! What the strict comparison is worth: the two replays are one walk in
//! the codec, with a flag for the places where they part (a transaction
//! the image holds, a torn tail, the mark, a missing header). So the
//! comparison tests those places and the final check of number and count;
//! it is not a second reading of the format, and a fault in the shared
//! walk (a transaction framed wrongly, an entry misread) shows in both and
//! passes it. Those are held by the checks that need no second reader:
//! each transaction builds again to the octets it was read from, and the
//! rebuilt journal replays the same.

use bacnet_objects::audit::AuditLogSnapshot;
use bacnet_objects::snapshot::audit_log;
use bacnet_objects::snapshot::journal::{
    Damage, DamageCause, Entry, HEADER_LEN, Head, Image, LenientReplay, MARK_LEN, MARK_OFFSET,
    MAX_TRANSACTION_LEN, Mark, MarkState, Replayed, SequenceCycle, StrictReplay,
    TRANSACTION_HEADER_LEN, TRANSACTIONS_OFFSET, Tail, TransactionBuilder, header,
};
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult,
};
use bacnet_types::enums::ObjectType;
use bacnet_types::error::PersistenceErrorKind;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};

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

/// How a replay parts with the transaction it stops at.
#[derive(Clone, Copy)]
enum Stop {
    Refuse,
    Early,
}

/// Run a lenient replay of `journal` to its end, refusing the transaction
/// at index `refuse_at` if it gets that far.
fn lenient<'a>(
    journal: &'a [u8],
    setup: &Setup,
    refuse_at: Option<usize>,
) -> Option<(Vec<Handed<'a>>, Replayed)> {
    stopped(journal, setup, refuse_at, Stop::Refuse)
}

fn stopped<'a>(
    journal: &'a [u8],
    setup: &Setup,
    refuse_at: Option<usize>,
    how: Stop,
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
            match how {
                Stop::Refuse => replay.refuse("refused by the harness"),
                // Finish with this transaction handed out and not kept:
                // as a caller that stops before asking for it.
                Stop::Early => {
                    let mut early =
                        LenientReplay::new(object(), journal, setup.image, setup.cycle).ok()?;
                    for _ in 0..handed.len() {
                        early.next_transaction();
                    }
                    return Some((handed, early.finish()));
                }
            }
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
    // The walk has ended, or its last transaction is refused: there is
    // nothing to take back, and the outcome must not move.
    replay.refuse("refused after the end");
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
    // No further than the file could have taken the numbers: the smallest
    // transaction is 21 octets.
    let room = (journal.len().saturating_sub(TRANSACTIONS_OFFSET) / 21) as u64;
    let mut base = replayed.last_number.max(generation);
    if let MarkState::At(mark) = replayed.mark {
        base = base.max(mark.generation);
    }
    assert!(
        replayed.highest_number <= base.saturating_add(room),
        "{replayed:?}"
    );
    let torn_by = setup
        .cycle
        .distance(replayed.replayed_record_count, replayed.torn_record_count);
    if replayed.tail == Tail::TornWrite {
        let reach = (journal.len().saturating_sub(TRANSACTIONS_OFFSET) / 13) as u64;
        assert!(torn_by <= reach, "{replayed:?}");
        assert!(replayed.consumed + TRANSACTION_HEADER_LEN <= journal.len());
    } else {
        assert_eq!(torn_by, 0, "{replayed:?}");
    }
    if matches!(replayed.tail, Tail::Torn | Tail::TornWrite) && replayed.head == Head::Written {
        let cut = &journal[..replayed.consumed];
        let (again, whole) = lenient(cut, setup, None).expect("this object's journal");
        assert_eq!(again[..], handed[..]);
        assert_eq!((whole.tail, whole.consumed), (Tail::Clean, cut.len()));
        assert_eq!(whole.last_number, replayed.last_number);
    }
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
    check_allocations(journal, &setup);
    check_audit(journal, &setup, &replayed);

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

        let (kept, early) =
            stopped(journal, &setup, Some(refuse_at), Stop::Early).expect("as before");
        assert_eq!(kept[..], handed[..refuse_at]);
        let unread = early.damage.expect("a transaction left unread is damage");
        assert_eq!(unread.cause, DamageCause::Unread);
        let mut same = early;
        same.damage = Some(Damage {
            cause: damage.cause,
            ..unread
        });
        assert_eq!(same, refused, "ending early is refusing the next");
    }
}

/// The record an Audit Log image of the setup holds under
/// `sequence_number`: a clock change of that many seconds.
pub fn audit_record(sequence_number: u64) -> BACnetAuditLogRecordResult {
    BACnetAuditLogRecordResult {
        sequence_number,
        record: BACnetAuditLogRecord {
            timestamp: (
                Date {
                    year: 126,
                    month: 12,
                    day: 12,
                    day_of_week: 6,
                },
                Time {
                    hour: 12,
                    minute: 0,
                    second: 0,
                    hundredths: 0,
                },
            ),
            datum: BACnetAuditLogDatum::TimeChange(sequence_number as u8 as f32),
        },
    }
}

/// The Audit Log image `image` stands for, or `None` when no image holds
/// those counts: its last `held` numbers, each under [`audit_record`].
fn audit_image(image: Image) -> Option<AuditLogSnapshot> {
    let held = u64::from(image.held.min(image.buffer_size));
    if image.generation == 0 || image.total_record_count < held {
        return None;
    }
    let first = image.total_record_count - held;
    Some(AuditLogSnapshot {
        object_identifier: object(),
        generation: image.generation,
        capacity: image.buffer_size,
        log_enable: true,
        total_record_count: image.total_record_count,
        records: (1..=held).map(|back| audit_record(first + back)).collect(),
        completed_receipts: Vec::new(),
        description: None,
    })
}

/// The most records an Audit Log's journal holds beside an image of
/// `image_len` octets, stated here from the design and not from the
/// store's code: the journal is never longer than twice the image, or
/// twice 64 KiB, or its header and one transaction of the longest kind,
/// whichever is most, nor than a slot may be; and no record's entry is
/// shorter than its kind, its number and its length (13 octets).
pub fn blank_journal_bound(image_len: usize) -> u64 {
    let hard_cap = (2 * image_len.max(64 * 1024)).clamp(
        TRANSACTIONS_OFFSET + MAX_TRANSACTION_LEN,
        audit_log::MAX_LEN,
    );
    ((hard_cap - TRANSACTIONS_OFFSET) / 13) as u64
}

/// Read `journal` as an Audit Log's start does, beside the image the
/// setup stands for, and hold the reading to the module's oracle.
/// `replayed` is the walk's outcome for the same journal and image.
fn check_audit(journal: &[u8], setup: &Setup, replayed: &Replayed) {
    let cycle = SequenceCycle::Unsigned64;
    if setup.cycle != cycle {
        return;
    }
    let Some(image) = setup.image.and_then(audit_image) else {
        return;
    };
    let slot = audit_log::encode_journaled(&image).expect("an image of the setup");
    let read = |journal: &[u8]| audit_log::recover(object(), [Some(&slot), None], journal);
    let recovery = read(journal).expect("a journal the walk took");
    let twice = read(journal).expect("a journal read once");
    assert!(same_reading(&twice, &recovery), "read twice: {twice:?}");
    let snapshot = recovery.snapshot.as_ref().expect("the image loads");
    assert_eq!(recovery.total_record_count, snapshot.total_record_count);
    assert_eq!(snapshot.generation, image.generation);
    let again = audit_log::encode_journaled(snapshot).expect("a state an image holds");
    let loaded = audit_log::decode(object(), &again).expect("the image loads back");
    assert!(
        format!("{loaded:?}") == format!("{snapshot:?}")
            && audit_log::encode_journaled(&loaded).as_ref() == Ok(&again),
        "the image loads back as {loaded:?}"
    );

    let from = image.total_record_count;
    if recovery.damaged && replayed.head == Head::Blank && replayed.damage.is_none() {
        assert_eq!(
            cycle.distance(from, recovery.total_record_count),
            blank_journal_bound(slot.len()),
            "{recovery:?}"
        );
    } else if recovery.damaged {
        // Forward only, within reach or to the mark's count.
        let moved = cycle.distance(from, recovery.total_record_count);
        let reach = (journal.len() / 13) as u64;
        let to_mark = matches!(replayed.mark, MarkState::At(mark)
            if cycle.distance(mark.total_record_count, recovery.total_record_count) <= reach);
        assert!(
            recovery.total_record_count == from || moved <= reach || to_mark,
            "{recovery:?} after {replayed:?}"
        );
    } else {
        assert_eq!(replayed.damage, None, "damage went unreported");
        assert_ne!(replayed.tail, Tail::TornWrite, "a torn write is damage");
        assert_ne!(replayed.head, Head::Blank, "a blank journal is damage");
        assert_eq!(
            recovery.total_record_count, replayed.replayed_record_count,
            "every transaction handed out was applied"
        );
    }
}

/// Whether two readings of one log are the same, a float by its bits: an
/// audit record can hold a REAL (a time change), and a NaN is not equal
/// to itself. Their `Debug` text holds every field, and prints every NaN
/// alike, so the snapshots' image octets are compared as well.
fn same_reading(left: &audit_log::Recovery, right: &audit_log::Recovery) -> bool {
    let image = |reading: &audit_log::Recovery| {
        reading
            .snapshot
            .as_ref()
            .map(|snapshot| audit_log::encode_journaled(snapshot).expect("a state an image holds"))
    };
    format!("{left:?}") == format!("{right:?}") && image(left) == image(right)
}

/// Replay `journal` both ways as a store would, keeping nothing, and fail
/// if the codec allocated.
fn check_allocations(journal: &[u8], setup: &Setup) {
    let before = crate::allocations();
    let Ok(mut replay) = LenientReplay::new(object(), journal, setup.image, setup.cycle) else {
        return;
    };
    let mut entries = 0usize;
    while let Some(transaction) = replay.next_transaction() {
        entries += transaction.entries().count();
    }
    let replayed = std::hint::black_box(replay.finish());
    if let Some(image) = setup.image
        && let Ok(mut strict) = StrictReplay::new(object(), journal, image, setup.cycle)
    {
        while let Some(transaction) = strict.next_transaction() {
            entries += transaction.entries().count();
        }
    }
    let allocated = crate::allocations() - before;
    assert_eq!(
        allocated, 0,
        "replay allocated ({entries} entries, {replayed:?})"
    );
}

#[cfg(test)]
mod seeds;

/// [`same_reading`] holds two readings of one image the same, a NaN
/// record too, and tells apart floats whose bits differ.
#[test]
fn same_reading_compares_floats_by_their_bits() {
    let reading = |value: f32| {
        let mut snapshot = AuditLogSnapshot {
            object_identifier: object(),
            generation: 1,
            capacity: 4,
            log_enable: true,
            total_record_count: 1,
            records: vec![audit_record(1)],
            completed_receipts: Vec::new(),
            description: None,
        };
        snapshot.records[0].record.datum = BACnetAuditLogDatum::TimeChange(value);
        let slot = audit_log::encode_journaled(&snapshot).unwrap();
        audit_log::recover(object(), [Some(&slot), None], &[]).unwrap()
    };
    let nan = reading(f32::NAN);
    assert!(same_reading(&nan, &reading(f32::NAN)));
    assert!(!same_reading(
        &nan,
        &reading(f32::from_bits(f32::NAN.to_bits() | 1))
    ));
    assert!(!same_reading(&reading(-0.0), &reading(0.0)));
    assert!(!same_reading(&nan, &reading(1.0)));
}
