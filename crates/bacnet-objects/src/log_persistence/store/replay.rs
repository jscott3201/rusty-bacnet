//! The one function that applies a journal's entries to a log's state,
//! and what a start recovers from a log's stored octets with it.
//!
//! A start's replay and a checkpoint's both go through
//! [`Replaying::apply`], and the tests hold the live log's buffer to it:
//! what a log serves and what its journal replays to are the same state.
//!
//! [`recover`] is the whole of a start's reading, with no storage call in
//! it: which image loads, what of the journal follows on from it, and what
//! the start must then do to storage ([`Finding`]).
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
//! warning. These three logs accept that, since their unsynchronized tail
//! may cost as much anyway; the Audit Log, whose records are acknowledged
//! once synchronized, must not use this rule. Octets a peer chose (a
//! record's contents) that spell a marker can only turn a hole into a
//! damage report.
//!
//! A cut that leaves a whole transaction behind it (the one kept after a
//! hole) cannot be followed by an append: that transaction's number is
//! spent, and replay takes a transaction only when it follows the last
//! one applied by one. The start writes an image instead
//! ([`super::start`]).

use alloc::collections::VecDeque;

use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;

use crate::log_persistence::LogSnapshot;
use crate::log_persistence::codec::{self, LogSettings, SnapshotRecord};
use crate::prelude::*;
use crate::snapshot::journal::{
    self, DamageCause, Entries, Entry, Head, Image, LenientReplay, Mark, MarkState, Replayed,
    SequenceCycle, Tail, transactions_after,
};

/// One entry, decoded and checked, waiting for the rest of its
/// transaction.
enum Step<R> {
    Append(R),
    Purge,
    State(journal::LogState),
    Settings(LogSettings),
}

/// A log's state with a journal's transactions being applied to it.
pub(crate) struct Replaying<R> {
    /// Everything but the records.
    head: LogSnapshot<R>,
    /// The resident records, oldest first.
    records: VecDeque<R>,
    /// The steps of the transaction in hand; kept for its allocation.
    steps: Vec<Step<R>>,
}

/// The number after `sequence_number`: 1 after 2^32 - 1, never 0.
fn next_sequence(sequence_number: u32) -> u32 {
    if sequence_number == u32::MAX {
        1
    } else {
        sequence_number + 1
    }
}

impl<R: SnapshotRecord> Replaying<R> {
    /// Start from `image`, as its slot held it.
    pub(crate) fn of(mut image: LogSnapshot<R>) -> Self {
        let records = VecDeque::from(core::mem::take(&mut image.records));
        Self {
            head: image,
            records,
            steps: Vec::new(),
        }
    }

    /// What the journal's codec needs to know of the image.
    pub(crate) fn image(&self) -> Image {
        Image {
            generation: self.head.generation,
            total_record_count: u64::from(self.head.total_record_count),
            buffer_size: self.head.buffer_size,
            held: u32::try_from(self.records.len()).unwrap_or(u32::MAX),
        }
    }

    /// Apply one transaction's `entries`, all of them or, when one does
    /// not fit a log, none: the label says why.
    ///
    /// The codec has checked the entries against the counts: each Append
    /// carries the next number, and a State the count as it stands. Here
    /// a record must decode, the settings too, and the state the
    /// transaction leaves must be one an image could hold. A log's
    /// journal holds no Replace and no Receipt, and never changes
    /// Buffer_Size: a start does that with an image. A Settings entry
    /// with no octets is a sync marker and changes nothing.
    pub(crate) fn apply(&mut self, entries: Entries<'_>) -> Result<(), &'static str> {
        self.steps.clear();
        let mut changes_head = false;
        for entry in entries {
            let step = match entry {
                Entry::Append { record, .. } => match R::decode_at(record, 0) {
                    Ok((decoded, end)) if end == record.len() => Step::Append(decoded),
                    Ok(_) => return Err("record has octets after its end"),
                    Err(_) => return Err("record does not decode"),
                },
                Entry::Purge => Step::Purge,
                Entry::State(state) => {
                    if state.buffer_size != self.head.buffer_size {
                        return Err("State entry changes Buffer_Size");
                    }
                    changes_head = true;
                    Step::State(state)
                }
                Entry::Settings([]) => continue,
                Entry::Settings(octets) => match codec::decode_settings(octets) {
                    Ok(settings) => {
                        changes_head = true;
                        Step::Settings(settings)
                    }
                    Err(_) => return Err("settings do not decode"),
                },
                Entry::Replace { .. } | Entry::Receipt { .. } => {
                    return Err("entry is not one a log's journal holds");
                }
            };
            self.steps.push(step);
        }
        // What the transaction leaves, worked out before anything changes.
        let capacity = self.head.buffer_size as usize;
        let mut held = self.records.len();
        let mut total = self.head.total_record_count;
        let mut next = changes_head.then(|| self.head.clone());
        for step in &self.steps {
            match step {
                Step::Append(_) => {
                    total = next_sequence(total);
                    held = held.saturating_add(1).min(capacity);
                }
                Step::Purge => held = 0,
                Step::State(state) => {
                    if let Some(next) = &mut next {
                        set_counts(next, state);
                    }
                }
                Step::Settings(settings) => {
                    if let Some(next) = &mut next {
                        set_settings(next, settings);
                    }
                }
            }
        }
        let before = self.head.total_record_count;
        let sound = match &mut next {
            Some(next) => {
                next.total_record_count = total;
                codec::validate_holding(next, held).is_ok()
            }
            None => {
                self.head.total_record_count = total;
                codec::validate_holding(&self.head, held).is_ok()
            }
        };
        if !sound {
            self.head.total_record_count = before;
            return Err("leaves a state no image holds");
        }
        for step in self.steps.drain(..) {
            match step {
                // As the buffer takes a record: a full one drops its
                // oldest, and one of no size only counts.
                Step::Append(record) if capacity > 0 => {
                    if self.records.len() >= capacity {
                        self.records.pop_front();
                    }
                    self.records.push_back(record);
                }
                Step::Purge => self.records.clear(),
                Step::Append(_) | Step::State(_) | Step::Settings(_) => {}
            }
        }
        if let Some(next) = next {
            self.head = next;
        }
        Ok(())
    }

    /// The state as a snapshot, its generation still the image's.
    pub(crate) fn into_snapshot(self) -> LogSnapshot<R> {
        let mut snapshot = self.head;
        snapshot.records = self.records.into();
        snapshot
    }
}

fn set_counts<R>(snapshot: &mut LogSnapshot<R>, state: &journal::LogState) {
    // The codec holds both counts to the cycle, which is 32 bits wide.
    let count = |number: u64| u32::try_from(number).unwrap_or(u32::MAX);
    snapshot.log_enable = state.log_enable;
    snapshot.stop_when_full = state.stop_when_full;
    snapshot.last_notify_record = count(state.last_notify_record);
    snapshot.records_since_notification_from = count(state.records_since_notification_from);
    snapshot.notification_threshold = state.notification_threshold;
}

fn set_settings<R>(snapshot: &mut LogSnapshot<R>, settings: &LogSettings) {
    snapshot.start_time = settings.start_time;
    snapshot.stop_time = settings.stop_time;
    snapshot.acquisition = settings.acquisition;
    snapshot
        .log_device_object_property
        .clone_from(&settings.log_device_object_property);
    snapshot.reporting.clone_from(&settings.reporting);
}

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
    /// it at this length.
    Cut(usize),
    /// A checkpoint or resync was cut short after its image: every
    /// transaction is in the image. Empty the journal with the image's
    /// mark.
    FinishEmpty,
    /// The image loaded and its journal is blank: on a file, records were
    /// lost with it. Warn, write an image and empty the journal.
    LostJournal,
    /// Damage. Keep a copy of the journal, warn, write the recovered
    /// state as an image and empty the journal.
    Damaged(DamageCause),
}

/// What a start recovers from a log's stored octets.
pub(crate) struct Recovered<R> {
    /// The state to serve: `None` for a log that starts as configured.
    pub(crate) snapshot: Option<LogSnapshot<R>>,
    /// The slot the image came from.
    pub(crate) slot: Option<usize>,
    /// That image's generation, total and length in octets.
    pub(crate) image: Option<(u64, u32, usize)>,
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
    pub(crate) total_record_count: u32,
    /// How many record numbers the damage skipped.
    pub(crate) skipped: u64,
}

/// The image a start chose.
struct Chosen<R> {
    slot: usize,
    snapshot: LogSnapshot<R>,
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
    /// is an empty slot, and more than a slot may hold is too long.
    pub(crate) fn of(slot: Option<&'a [u8]>) -> Self {
        match slot {
            None | Some([]) => Self::Empty,
            Some(octets) if octets.len() > crate::log_persistence::codec::MAX_SNAPSHOT_BYTES => {
                Self::TooLong
            }
            Some(octets) => Self::Held(octets),
        }
    }
}

fn count(number: u64) -> u32 {
    u32::try_from(number).unwrap_or(u32::MAX)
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
/// object or of a version this build does not read, and two slots that
/// both hold octets and both fail to load, as 0.16 refuses them.
pub(crate) fn recover<R: SnapshotRecord>(
    object: ObjectIdentifier,
    slots: [SlotRead<'_>; 2],
    journal: Option<&[u8]>,
) -> Result<Recovered<R>, PersistenceError> {
    let too_long =
        || crate::snapshot::damaged("is longer than a slot may be").in_format(codec::WHAT);
    let mut newest: Option<Chosen<R>> = None;
    let mut passed_over = [None, None];
    for (slot, read) in slots.into_iter().enumerate() {
        let decoded = match read {
            SlotRead::Empty => continue,
            SlotRead::TooLong => Err(too_long()),
            SlotRead::Held(octets) => codec::decode::<R>(octets, object).map(|snapshot| {
                let version = octets
                    .get(8..10)
                    .and_then(|field| field.first_chunk::<2>())
                    .map_or(0, |field| u16::from_be_bytes(*field));
                (snapshot, version, octets.len())
            }),
        };
        match decoded {
            Err(error) if !error.is_damage() => return Err(error),
            Err(error) => {
                if let Some(entry) = passed_over.get_mut(slot) {
                    *entry = Some(error);
                }
            }
            Ok((snapshot, version, length)) => match &newest {
                Some(current) if current.snapshot.generation > snapshot.generation => {}
                Some(current) if current.snapshot.generation == snapshot.generation => {
                    if current.snapshot != snapshot {
                        return Err(crate::snapshot::damaged(
                            "slots hold different snapshots of one generation",
                        )
                        .in_format(codec::WHAT));
                    }
                }
                _ => {
                    newest = Some(Chosen {
                        slot,
                        snapshot,
                        version,
                        length,
                    });
                }
            },
        }
    }
    let cycle = SequenceCycle::Unsigned32;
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
                    count(replayed.total_record_count),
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
            slot: None,
            image: None,
            passed_over,
            finding: content.map_or(Finding::FirstOpen, Finding::Damaged),
            last_number: 0,
            highest_number,
            total_record_count,
            skipped: u64::from(total_record_count),
        });
    };
    let generation = newest.snapshot.generation;
    let image = Some((
        generation,
        newest.snapshot.total_record_count,
        newest.length,
    ));
    let upgrade = newest.version < codec::SCHEMA_VERSION;
    let slot = Some(newest.slot);
    let mut replaying = Replaying::of(newest.snapshot);
    let Some(journal) = journal else {
        let snapshot = replaying.into_snapshot();
        return Ok(Recovered {
            total_record_count: snapshot.total_record_count,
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
    let finding = finding(journal, &replayed, &of_image, upgrade);
    let mut snapshot = replaying.into_snapshot();
    let mut skipped = 0;
    if matches!(finding, Finding::Damaged(_)) {
        // The lost numbers are skipped, never given to other records.
        skipped = replayed.skipped(cycle);
        snapshot.total_record_count = count(replayed.total_record_count);
    }
    Ok(Recovered {
        total_record_count: snapshot.total_record_count,
        snapshot: Some(snapshot),
        slot,
        image,
        passed_over,
        finding,
        last_number: replayed.last_number,
        highest_number: replayed.highest_number.max(generation),
        skipped,
    })
}

/// What a replay onto an image that loaded leaves a start to do.
fn finding(journal: &[u8], replayed: &Replayed, image: &Image, upgrade: bool) -> Finding {
    let mut cut = false;
    if let Some(damage) = replayed.damage {
        // A failed checksum with no sync marker after it: see the module.
        cut = replayed.tail == Tail::Damaged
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
        return Finding::LostJournal;
    }
    let of_image = MarkState::At(Mark {
        generation: image.generation,
        total_record_count: image.total_record_count,
    });
    if replayed.mark != of_image {
        return if replayed.applied == 0 {
            Finding::FinishEmpty
        } else {
            // Transactions follow an image the mark is not for. They
            // applied; an image of the result puts the mark right.
            Finding::Damaged(DamageCause::MarkNotImage)
        };
    }
    match (cut, replayed.tail) {
        (true, _) | (_, Tail::Torn | Tail::TornWrite) => Finding::Cut(replayed.consumed),
        _ => Finding::Sound,
    }
}
