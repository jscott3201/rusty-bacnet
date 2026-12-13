//! The image family: what the writer, the start and the replay need to
//! know of the image a log keeps beside its journal.
//!
//! There is one writer ([`super::writer`]), one start ([`super::start`])
//! and one reading of stored octets ([`super::replay`]). The counter, the
//! spare slot, the checkpoint, the image from memory and the rule that a
//! journal takes appends only at the number replay expects next are in
//! them once, for every log. What differs from one kind of log to the
//! next is here:
//!
//! - the **image**: the snapshot type, its codec, its schema version and
//!   the most octets a slot may hold;
//! - the **applier** ([`Apply`]): what a journal's entries do to that
//!   image, which is also which entries the family's journal may hold;
//! - the **count**: the cycle its record numbers run round, which is the
//!   width of Total_Record_Count. The shared code carries every count in
//!   64 bits, as the journal's codec does, and the family narrows it;
//! - the **policy** ([`Policy`]): the few places where the writer and the
//!   start do one thing for a log whose appends are promised only at its
//!   cadence, and another for a log that has acknowledged every record
//!   it stored.
//!
//! The log's own side stays with the family, outside this trait: what it
//! queues as it changes, when it asks for a sync, and what it does when
//! the writer refuses. [`super::logs`] is the family of the Trend Log,
//! the Trend Log Multiple and the Event Log.

use bacnet_types::error::PersistenceError;
use bacnet_types::primitives::ObjectIdentifier;

use crate::prelude::*;
use crate::snapshot::journal::{Entry, Image, SequenceCycle};

/// One kind of image, and how the shared writer, start and replay treat
/// the logs that keep it. A family is a type with no value.
pub(crate) trait ImageFamily: 'static {
    /// A whole image in memory: what a slot decodes to.
    type Snapshot: PartialEq + Send + 'static;
    /// That image with a journal's transactions being applied to it.
    type Replaying: Apply<Snapshot = Self::Snapshot>;

    /// What an error about one of the family's images is led by.
    const WHAT: &'static str;
    /// The schema version [`encode`](Self::encode) writes. An image of a
    /// lower one that loads is written again at the first open, so that a
    /// build which knows no journal refuses the files from then on.
    const SCHEMA_VERSION: u16;
    /// The most octets a slot may hold, and the journal's limit too.
    const MAX_IMAGE_OCTETS: usize;
    /// The cycle the family's record numbers run round.
    const CYCLE: SequenceCycle;
    /// The least the journal's hard cap ever is. The cap is twice the
    /// length a checkpoint is due at, which for a small image is 128 KiB.
    /// A family whose side must fit every change into one transaction
    /// (it has no image from memory to fall back on for a long one) names
    /// the longest transaction here, so that an emptied journal always
    /// has room for it.
    const MIN_HARD_CAP: usize;
    /// Where the writer and the start differ for this family.
    const POLICY: Policy;

    /// A slot's octets for `snapshot`.
    fn encode(snapshot: &Self::Snapshot) -> Result<Vec<u8>, PersistenceError>;

    /// The snapshot a slot's `octets` hold for `object`. Damage must
    /// [say so](PersistenceError::is_damage): the other slot may still
    /// serve. A sound image this log must not take (another object's, a
    /// version this build does not read) must not, and refuses the start.
    fn decode(octets: &[u8], object: ObjectIdentifier) -> Result<Self::Snapshot, PersistenceError>;

    /// The schema version a slot that decoded was written in. Both image
    /// formats keep it in octets 8 and 9, after an eight-octet tag.
    fn written_version(octets: &[u8]) -> u16 {
        octets
            .get(8..10)
            .and_then(|field| field.first_chunk::<2>())
            .map_or(0, |field| u16::from_be_bytes(*field))
    }

    /// The image's generation: the number of the last transaction folded
    /// into it.
    fn generation(snapshot: &Self::Snapshot) -> u64;

    /// Give the image the number the writer wrote it under.
    fn set_generation(snapshot: &mut Self::Snapshot, generation: u64);

    /// The image's Total_Record_Count.
    fn total_record_count(snapshot: &Self::Snapshot) -> u64;

    /// Move the image's Total_Record_Count to `count`, a number of the
    /// family's [cycle](Self::CYCLE): a start does, past every number a
    /// damaged journal shows was given out.
    fn set_total_record_count(snapshot: &mut Self::Snapshot, count: u64);

    /// Start applying a journal to `image`, as its slot held it.
    fn replaying(image: Self::Snapshot) -> Self::Replaying;
}

/// A family's image with a journal's transactions being applied to it:
/// the one place that says what each entry does. A start's replay and a
/// checkpoint's both go through it.
pub(crate) trait Apply {
    /// The family's snapshot.
    type Snapshot;

    /// What the journal's codec needs to know of the image as it stands.
    fn image(&self) -> Image;

    /// Apply one transaction's `entries`, all of them or, when one does
    /// not fit the family's log, none: the label says why. The codec has
    /// checked the entries against the counts before this is called. A
    /// live log applies the entries it queued through here too, once
    /// their sync has returned, so what it serves is what a replay of its
    /// journal makes.
    fn apply<'a>(&mut self, entries: impl Iterator<Item = Entry<'a>>) -> Result<(), &'static str>;

    /// The image came from a slot of `octets` written in the family's
    /// own schema version: a family that measures its state as an image
    /// starts from that length rather than encoding the state.
    fn slot_octets(&mut self, octets: usize) {
        let _ = octets;
    }

    /// The octets the state takes as an image, for a family that keeps
    /// that measure and has taken it.
    fn image_octets(&self) -> Option<usize> {
        None
    }

    /// The state as a snapshot, its generation still the image's.
    fn into_snapshot(self) -> Self::Snapshot;
}

/// Where the writer and the start do one thing for one family and another
/// for the next. Each switch names what the stricter family does; the
/// three logs of [`super::logs`] set none.
///
/// Two things a sketch of this had are not here. A hole rule without
/// markers, or markers without the rule, is no family's: the rule is safe
/// only where the writer appends a marker after each sync, so one switch
/// carries both. And what a log does about a change the journal cannot
/// carry is its own side's, not the writer's: the writer refuses such an
/// append for every family, and the three logs' side answers a refusal
/// with an image from memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Policy {
    /// The writer appends no sync marker, and a start never reads a
    /// failed checksum as a hole: every transaction that fails one is
    /// damage. For a log that synchronizes each transaction before it
    /// answers for it, where no append is left unpromised for a power
    /// loss to take ([`super::replay`], "A hole is not damage").
    pub(crate) no_sync_markers: bool,
    /// A last transaction that was begun and not finished is damage, not
    /// a tail to cut: the log may have answered for it. The start keeps
    /// the copy and moves Total_Record_Count past what the torn octets
    /// show.
    pub(crate) torn_write_is_damage: bool,
    /// A start that cannot keep its copy of a damaged journal does not
    /// go on with a warning: it is handed back unfinished, with the files
    /// as they were found and the storage still open and locked, for the
    /// family's side to refuse records and try the copy again
    /// ([`super::start::Unfinished`]).
    pub(crate) copy_failure_refuses: bool,
    /// A journal longer than a journal may be refuses the start, in place
    /// of being set aside as damage.
    pub(crate) over_cap_journal_refuses: bool,
    /// A journal with no header beside an image of this build is damage:
    /// the log wrote that journal before its first image, and every
    /// record since the image was in it. There is nothing to read a
    /// number from, so Total_Record_Count moves on by the most records a
    /// journal under the log's hard cap can hold: no lost record's
    /// number is given out again, and a reader sees the gap. The three
    /// logs warn and carry on, the count where the image left it, which
    /// is the same loss without the report a damaged start makes.
    pub(crate) blank_journal_is_damage: bool,
    /// The writer never joins two queued transactions into one. Each is
    /// one request's change, which the log answers for by itself: joined,
    /// one request's entry that does not fit at a replay would take the
    /// other request's with it, since a transaction applies whole or not
    /// at all, and damage to the one would lose both. The three logs'
    /// queued transactions are cadence's worth of records each, and a
    /// writer that ran behind appends a run of them as one.
    pub(crate) one_transaction_a_change: bool,
}

impl Policy {
    /// The policy of a log whose appends are promised at its cadence.
    pub(crate) const AT_CADENCE: Self = Self {
        no_sync_markers: false,
        torn_write_is_damage: false,
        copy_failure_refuses: false,
        over_cap_journal_refuses: false,
        blank_journal_is_damage: false,
        one_transaction_a_change: false,
    };

    /// The policy of a log that synchronizes every transaction before it
    /// answers for it: every switch.
    pub(crate) const ACKNOWLEDGED: Self = Self {
        no_sync_markers: true,
        torn_write_is_damage: true,
        copy_failure_refuses: true,
        over_cap_journal_refuses: true,
        blank_journal_is_damage: true,
        one_transaction_a_change: true,
    };
}
