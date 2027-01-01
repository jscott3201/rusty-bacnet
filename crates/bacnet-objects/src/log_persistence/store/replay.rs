//! What a start recovers from a log's stored octets, for any image
//! family ([`ImageFamily`]).
//!
//! [`recover`] is the whole of a start's reading, with no storage call in
//! it: which image loads, what of the journal follows on from it through
//! the family's applier, and what the start must then do to storage
//! ([`Finding`]).
//!
//! # A hole is not damage
//!
//! A file system that allocates late can lose an append that no sync
//! covered and keep a later one, leaving zeros, or part of a transaction,
//! with whole transactions after it. Read alone that is damage in the
//! middle of the journal, and an ordinary power cut would leave a damaged
//! copy and a warning behind. The writer therefore appends a *sync
//! marker* after each sync of the journal: a transaction holding one
//! Settings entry with no octets, which changes nothing. A transaction
//! that fails a checksum with **no marker found whole after it** lies in
//! octets no sync is known to have covered, where nothing was promised:
//! the journal is cut there, as a torn tail is, with no copy and no
//! warning. With a marker after it, a sync covered the failed octets, and
//! it is damage.
//!
//! What this gives up: damage is reported only while a marker still
//! verifies after it. Media damage that takes a failed transaction and
//! every marker after it is cut silently, synchronized or not. That is
//! damage to the transactions of the last sync when a power loss kept its
//! marker from becoming durable, and also, with no power loss at all,
//! damage to the journal's last sector, which holds the newest marker
//! with the transactions before it. Either way it costs at most about one
//! cadence of synchronized records, which go without a damaged copy or a
//! warning. The three logs of [`super::logs`] accept that, since their
//! unsynchronized tail may cost as much anyway. A family whose records
//! are acknowledged once synchronized must not use this rule, and sets
//! [`Policy::no_sync_markers`]: its writer appends no marker, and every
//! failed checksum is damage. Octets a peer chose (a record's contents)
//! that spell a marker can only turn a hole into a damage report.
//!
//! A cut that leaves a whole transaction behind it (the one kept after a
//! hole) cannot be followed by an append: that transaction's number is
//! spent, and replay takes a transaction only when it follows the last
//! one applied by one. The start writes an image instead
//! ([`super::start`]).

use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;

use super::family::{Apply, ImageFamily, Policy};
use super::writer::hard_cap_beside;
use crate::snapshot::journal::{
    self, DamageCause, Entry, Head, Image, LenientReplay, Mark, MarkState, Replayed, SequenceCycle,
    Tail, transactions_after,
};

/// What a start must do to storage for what [`recover`] read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Finding {
    /// Nothing: the journal follows its image to its end.
    Sound,
    /// No image and nothing after one: a new log, or a first open that
    /// was cut short. Write the first image and the mark for it.
    FirstOpen,
    /// An image 0.16 wrote, which has no journal. Write it again as this
    /// build's, one generation on, and the mark for it.
    Upgrade,
    /// The journal ends in a transaction that was never whole, or in one
    /// that failed a checksum where no sync is known to have reached: cut
    /// it at this length. A family may read neither as a cut
    /// ([`Policy`]).
    Cut(usize),
    /// A checkpoint or resync was cut short after its image: every
    /// transaction is in the image. Empty the journal with the image's
    /// mark.
    FinishEmpty,
    /// The image loaded and its journal is blank: on a file, records were
    /// lost with it. Warn, write an image and empty the journal. A family
    /// may read it as damage ([`Policy`]).
    LostJournal,
    /// Damage. Keep a copy of the journal, warn, write the recovered
    /// state as an image and empty the journal.
    Damaged(DamageCause),
}

/// What a start recovers from a log's stored octets.
pub(crate) struct Recovered<F: ImageFamily> {
    /// The state to serve: `None` for a log that starts as configured.
    pub(crate) snapshot: Option<F::Snapshot>,
    /// The octets that state takes as an image, for a family whose
    /// applier keeps that measure and took it ([`Apply::image_octets`]).
    pub(crate) image_octets: Option<usize>,
    /// The slot the image came from.
    pub(crate) slot: Option<usize>,
    /// That image's generation, total and length in octets.
    pub(crate) image: Option<(u64, u64, usize)>,
    /// The slots passed over as damaged.
    pub(crate) passed_over: [Option<PersistenceError>; 2],
    pub(crate) finding: Finding,
    /// The number of the last transaction applied; the image's generation
    /// when there was none, and 0 without an image.
    pub(crate) last_number: u64,
    /// The highest number that verifies anywhere: the counter goes on
    /// above it.
    pub(crate) highest_number: u64,
    /// Total_Record_Count to go on from when there is no state to serve:
    /// past every number the journal shows was given out.
    pub(crate) total_record_count: u64,
    /// How many record numbers the damage skipped.
    pub(crate) skipped: u64,
}

/// The image a start chose.
struct Chosen<F: ImageFamily> {
    slot: usize,
    snapshot: F::Snapshot,
    /// The schema version its slot was written in.
    version: u16,
    /// Its slot's octets.
    length: usize,
}

/// A slot as a start read it: nothing, its octets, or longer than a slot
/// may be and not read.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SlotRead<'a> {
    Empty,
    Held(&'a [u8]),
    TooLong,
}

impl<'a> SlotRead<'a> {
    /// A slot's octets as a caller holds them whole: none, or no octets,
    /// is an empty slot, and more than `most`, the most a slot of the
    /// family may hold, is too long.
    pub(crate) fn of(slot: Option<&'a [u8]>, most: usize) -> Self {
        match slot {
            None | Some([]) => Self::Empty,
            Some(octets) if octets.len() > most => Self::TooLong,
            Some(octets) => Self::Held(octets),
        }
    }
}

/// Whether a transaction holding only a sync marker verifies in `journal`
/// at or after `from`, numbered above `last_number`.
fn marker_after(journal: &[u8], from: usize, last_number: u64) -> bool {
    transactions_after(journal, from).any(|transaction| {
        let mut entries = transaction.entries();
        transaction.number() > last_number
            && matches!(entries.next(), Some(Entry::Settings([])))
            && entries.next().is_none()
    })
}

/// Read a log's stored octets as a start does: choose the image, replay
/// what of `journal` follows on from it, and say what is left to do.
/// `journal` is `None` for one longer than a journal may be, which was
/// not read.
///
/// Refuses what a start refuses: a sound image or journal of another
/// object or of a version this build does not read, two slots that both
/// hold octets and both fail to load, as 0.16 refuses them, two slots of
/// one generation whose images encode to different octets, and, for a
/// family that says so, a journal too long to read.
///
/// A tie between the slots is decided by the octets the two images
/// encode to, not by comparing values: a record holding a NaN matches
/// itself, and -0.0 differs from +0.0, as `audit_log::newest` decides.
/// Of a tie, an image that decodes but does not encode is damage, and
/// its slot is passed over for the other, as one that does not decode is.
pub(crate) fn recover<F: ImageFamily>(
    object: ObjectIdentifier,
    slots: [SlotRead<'_>; 2],
    journal: Option<&[u8]>,
) -> Result<Recovered<F>, PersistenceError> {
    if journal.is_none() && F::POLICY.over_cap_journal_refuses {
        return Err(
            crate::snapshot::damaged("is longer than a journal may be").in_format(journal::WHAT)
        );
    }
    let too_long = || crate::snapshot::damaged("is longer than a slot may be").in_format(F::WHAT);
    let mut newest: Option<Chosen<F>> = None;
    let mut passed_over = [None, None];
    // The longest slot, sound or not: the journal's hard cap follows the
    // newest image's length, and a slot that failed to load may be it.
    let mut longest_slot = 0;
    for (slot, read) in slots.into_iter().enumerate() {
        let decoded = match read {
            SlotRead::Empty => continue,
            SlotRead::TooLong => {
                longest_slot = F::MAX_IMAGE_OCTETS;
                Err(too_long())
            }
            SlotRead::Held(octets) => {
                longest_slot = longest_slot.max(octets.len());
                F::decode(octets, object)
                    .map(|snapshot| (snapshot, F::written_version(octets), octets.len()))
            }
        };
        let (snapshot, version, length) = match decoded {
            Err(error) if !error.is_damage() => return Err(error),
            Err(error) => {
                if let Some(entry) = passed_over.get_mut(slot) {
                    *entry = Some(error);
                }
                continue;
            }
            Ok(decoded) => decoded,
        };
        let generation = F::generation(&snapshot);
        let [held, found] = match newest.as_ref().map(|current| &current.snapshot) {
            Some(current) if F::generation(current) > generation => continue,
            Some(current) if F::generation(current) == generation => {
                crate::snapshot::tie(F::encode(current), F::encode(&snapshot), F::WHAT)?
            }
            _ => [None, None],
        };
        if let Some(error) = held {
            // The slot held so far does not encode: passed over for this.
            if let Some(entry) = newest
                .take()
                .and_then(|current| passed_over.get_mut(current.slot))
            {
                *entry = Some(error);
            }
        }
        if let Some(error) = found {
            if let Some(entry) = passed_over.get_mut(slot) {
                *entry = Some(error);
            }
        } else if newest
            .as_ref()
            .is_none_or(|current| F::generation(&current.snapshot) < generation)
        {
            newest = Some(Chosen {
                slot,
                snapshot,
                version,
                length,
            });
        }
    }
    let cycle = F::CYCLE;
    let Some(newest) = newest else {
        // No image. Nothing is replayed onto an empty log; the journal
        // only says whether there ever was one.
        let (head, content, highest_number, total_record_count) = match journal {
            Some(journal) => {
                let replayed = LenientReplay::new(object, journal, None, cycle)?.finish();
                (
                    replayed.head,
                    replayed.damage.map(|damage| damage.cause),
                    replayed.highest_number,
                    replayed.total_record_count,
                )
            }
            None => (Head::Written, Some(DamageCause::Length), 0, 0),
        };
        // This build writes a journal's header before its first image, so
        // a slot that fails to load beside a journal with none is not a
        // first open cut short: it is a 0.16 log's damage, refused as
        // 0.16 refuses it.
        if let (None, Head::Blank, Some(error)) =
            (content, head, passed_over.iter().flatten().next())
        {
            return Err(error.clone());
        }
        return Ok(Recovered {
            snapshot: None,
            image_octets: None,
            slot: None,
            image: None,
            passed_over,
            finding: content.map_or(Finding::FirstOpen, Finding::Damaged),
            last_number: 0,
            highest_number,
            total_record_count,
            skipped: total_record_count,
        });
    };
    let generation = F::generation(&newest.snapshot);
    let image = Some((
        generation,
        F::total_record_count(&newest.snapshot),
        newest.length,
    ));
    let upgrade = newest.version < F::SCHEMA_VERSION;
    let slot = Some(newest.slot);
    let mut replaying = F::replaying(newest.snapshot);
    if !upgrade {
        replaying.slot_octets(newest.length);
    }
    let Some(journal) = journal else {
        let snapshot = replaying.into_snapshot();
        return Ok(Recovered {
            image_octets: None,
            total_record_count: F::total_record_count(&snapshot),
            snapshot: Some(snapshot),
            slot,
            image,
            passed_over,
            finding: Finding::Damaged(DamageCause::Length),
            last_number: generation,
            highest_number: generation,
            skipped: 0,
        });
    };
    let of_image = replaying.image();
    let mut replay = LenientReplay::new(object, journal, Some(of_image), cycle)?;
    while let Some(transaction) = replay.next_transaction() {
        if let Err(detail) = replaying.apply(transaction.entries()) {
            replay.refuse(detail);
        }
    }
    let replayed = replay.finish();
    let finding = finding(journal, &replayed, &of_image, upgrade, F::POLICY);
    let image_octets = replaying.image_octets();
    let mut snapshot = replaying.into_snapshot();
    let mut skipped = 0;
    let mut highest_number = replayed.highest_number.max(generation);
    if finding == Finding::Damaged(DamageCause::TornTail) {
        // The torn transaction was the next one: its number is spent,
        // and the kept copy holds its header. The image this start writes
        // goes above it.
        highest_number = highest_number.max(replayed.last_number.saturating_add(1));
    }
    if matches!(finding, Finding::Damaged(_)) {
        // The lost numbers are skipped, never given to other records.
        let from = replayed.replayed_record_count;
        let mut total = replayed.total_record_count;
        if F::POLICY.torn_write_is_damage
            && replayed.tail == Tail::TornWrite
            && cycle.distance(from, replayed.torn_record_count) > cycle.distance(from, total)
        {
            // Nor are the numbers the torn transaction's readable
            // entries carried.
            total = replayed.torn_record_count;
        }
        if finding == Finding::Damaged(DamageCause::Blank) {
            // Nothing is left to read a number from. Every record the
            // lost journal held was numbered after the image, and a
            // journal holds no more of them than its hard cap has room
            // for: the count goes past them all.
            total = advanced(cycle, from, most_records_in_a_journal::<F>(longest_slot));
        }
        if cycle.distance(from, total) > cycle.last() / 2 {
            // More than half the cycle on is behind, in numbers that
            // come round: a count read out of damage that says so is no
            // count to go on from, and an image under it would not hold
            // together. The count stays.
            total = from;
        }
        skipped = cycle.distance(from, total);
        F::set_total_record_count(&mut snapshot, total);
    }
    Ok(Recovered {
        total_record_count: F::total_record_count(&snapshot),
        snapshot: Some(snapshot),
        image_octets,
        slot,
        image,
        passed_over,
        finding,
        last_number: replayed.last_number,
        highest_number,
        skipped,
    })
}

/// The octets the shortest Append entry takes in a journal: its kind,
/// its number, its record's length, and a record of no octets. No record
/// is that short, so no journal holds more records than its octets
/// divided by this.
const SHORTEST_APPEND_OCTETS: usize = 1 + 8 + 4;

/// The most records a journal of family `F` can have held beside slots
/// of which the longest is `longest_slot` octets: what its hard cap has
/// room for after the header, in the shortest entries, as if no
/// transaction took any framing.
fn most_records_in_a_journal<F: ImageFamily>(longest_slot: usize) -> u64 {
    let room = hard_cap_beside::<F>(longest_slot).saturating_sub(journal::TRANSACTIONS_OFFSET);
    u64::try_from(room / SHORTEST_APPEND_OCTETS).unwrap_or(u64::MAX)
}

/// The count `by` records after `from`, round the cycle (1 follows the
/// last number). A `by` of the whole cycle or more comes round to
/// `from`: nothing is skipped by a figure that says nothing.
fn advanced(cycle: SequenceCycle, from: u64, by: u64) -> u64 {
    let last = cycle.last();
    if by >= last || from > last {
        return from;
    }
    match last.checked_sub(from) {
        Some(left) if by <= left => from.saturating_add(by),
        Some(left) => by.saturating_sub(left),
        None => from,
    }
}

/// What a replay onto an image that loaded leaves a start to do, under
/// the family's `policy`.
fn finding(
    journal: &[u8],
    replayed: &Replayed,
    image: &Image,
    upgrade: bool,
    policy: Policy,
) -> Finding {
    let mut cut = false;
    if let Some(damage) = replayed.damage {
        // A failed checksum with no sync marker after it: see the module.
        cut = !policy.no_sync_markers
            && replayed.tail == Tail::Damaged
            && matches!(
                damage.cause,
                DamageCause::HeaderChecksum | DamageCause::BodyChecksum
            )
            && !marker_after(journal, damage.offset, replayed.last_number);
        if !cut {
            return Finding::Damaged(damage.cause);
        }
    }
    if upgrade {
        // Whatever a journal beside a 0.16 image holds, the image is
        // written again as this build's and the journal emptied.
        return Finding::Upgrade;
    }
    if replayed.head == Head::Blank {
        return if policy.blank_journal_is_damage {
            Finding::Damaged(DamageCause::Blank)
        } else {
            Finding::LostJournal
        };
    }
    let of_image = MarkState::At(Mark {
        generation: image.generation,
        total_record_count: image.total_record_count,
    });
    if replayed.mark != of_image {
        return if replayed.applied == 0 {
            if policy.torn_write_is_damage && replayed.tail == Tail::TornWrite {
                // Nothing says whether the image holds what tore: its
                // number was never verified with its body. Such a
                // family keeps the journal as evidence here too.
                Finding::Damaged(DamageCause::TornTail)
            } else {
                Finding::FinishEmpty
            }
        } else {
            // Transactions follow an image the mark is not for. They
            // applied; an image of the result puts the mark right.
            Finding::Damaged(DamageCause::MarkNotImage)
        };
    }
    match (cut, replayed.tail) {
        // The log may have answered for the transaction that tore.
        (false, Tail::TornWrite) if policy.torn_write_is_damage => {
            Finding::Damaged(DamageCause::TornTail)
        }
        (true, _) | (_, Tail::Torn | Tail::TornWrite) => Finding::Cut(replayed.consumed),
        _ => Finding::Sound,
    }
}
