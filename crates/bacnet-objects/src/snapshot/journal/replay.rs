//! Replay: the walk over a journal's transactions, lenient for a start and
//! strict for a checkpoint.

use bacnet_types::primitives::ObjectIdentifier;

use super::entry::{self, Entries, Entry};
use super::frame::{self, Framed, HeadRead, is_all};
use super::search;
use super::{Mark, PersistenceError, SequenceCycle, TRANSACTIONS_OFFSET, WHAT};

/// What replay needs to know of the image a journal follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image {
    /// Its generation: transactions numbered up to it are in it.
    pub generation: u64,
    /// Its Total_Record_Count.
    pub total_record_count: u64,
    /// Its Buffer_Size.
    pub buffer_size: u32,
    /// How many records it holds.
    pub held: u32,
}

/// What a journal starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    /// The object's header.
    Written,
    /// No journal yet: no octets, all 0xFF (erased flash), all zero, or a
    /// header cut short as it was first written. It replays as an empty
    /// journal with a zero mark; its header is still to be written.
    Blank,
}

/// The checkpoint mark as read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkState {
    /// All zero: no image has been written for this journal yet.
    Zero,
    /// A mark whose checksum passes.
    At(Mark),
    /// Octets that are not a mark, or one whose checksum fails.
    Bad,
}

/// How a lenient replay ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tail {
    /// At the journal's end: the last octet, or a remainder that is all
    /// 0xFF.
    Clean,
    /// At a transaction that was never written whole: fewer octets than a
    /// transaction header, a header naming more octets than follow, or a
    /// remainder that is all zero. Cut the journal at
    /// [`consumed`](Replayed::consumed).
    Torn,
    /// At a last transaction that was started and not finished, in one of
    /// two shapes. Its header verifies and the file is as long as it says,
    /// but its whole checksum fails, and nothing follows it but octets
    /// that are all zero or all 0xFF. Or its header fails its checksum,
    /// and every octet after the header's sixteen, if there is any, is
    /// zero, or every one is 0xFF. A file system that lengthens a file
    /// before the data reaches it leaves either after a power cut.
    ///
    /// A tail of zeros that starts where a transaction would is already
    /// [`Torn`](Self::Torn); this gives the same trust to one that starts
    /// inside a transaction. Anything else written after the failed part
    /// (a mix of the two fills included) is damage, and no search decides
    /// it. The replay ends at [`consumed`](Replayed::consumed) with no
    /// damage reported. What a store does is its own: a log whose appends
    /// were not yet promised cuts the tail and carries on; one that had
    /// acknowledged the transaction treats it as damage and skips to
    /// [`torn_record_count`](Replayed::torn_record_count).
    TornWrite,
    /// At damage, which [`Replayed::damage`] describes.
    Damaged,
}

/// Why a journal is damaged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum DamageCause {
    /// The file's header is not one, or fails its checksum. Nothing was
    /// replayed.
    Header,
    /// No image verified, and the journal holds a mark or a transaction.
    NoImage,
    /// The mark fails its checksum.
    MarkChecksum,
    /// The mark names a generation above the image's: a newer image was
    /// lost.
    MarkAhead,
    /// A transaction header fails its checksum, with octets after the
    /// header that are neither all zero nor all 0xFF.
    HeaderChecksum,
    /// A header that verifies names an empty body, or one past the
    /// transaction cap.
    Length,
    /// A transaction's whole checksum fails, and it is not the last thing
    /// written (see [`Tail::TornWrite`]).
    BodyChecksum,
    /// The first transaction after the image is numbered more than one
    /// above its generation.
    FirstNumber,
    /// A later transaction is not numbered one above the one before.
    Number,
    /// A body that is not a run of entries.
    Entry,
    /// An entry that does not fit the counts: an Append out of sequence, a
    /// Replace when no record is held or of a number not yet given out,
    /// or a State that moves Total_Record_Count or carries a number
    /// outside the cycle. Whether a Replace names a record still held is
    /// the caller's to check, and to refuse.
    DoesNotFit,
    /// The caller refused the transaction, with this reason.
    Refused(&'static str),
    /// The caller finished while a transaction that follows on was still
    /// to be handed out. It and all after it are treated as refused: the
    /// outcome covers what was handed out and no more.
    Unread,
    /// The journal ends in a torn tail. Strict replay reports it; a
    /// lenient one ends at [`Tail::Torn`] or [`Tail::TornWrite`] with no
    /// damage, and a store that had acknowledged the torn transaction
    /// names this cause for it.
    TornTail,
    /// Strict replay only: a transaction the image already holds.
    Folded,
    /// The journal has no header. A strict replay reports it; a lenient
    /// one replays such a journal as an empty one with no damage, and a
    /// store whose log wrote the header before its first image names
    /// this cause for one found beside an image.
    Blank,
    /// Strict replay only: the mark is not the image's.
    MarkNotImage,
}

impl DamageCause {
    /// The cause in words, for a log line or an error.
    pub const fn detail(&self) -> &'static str {
        match self {
            Self::Header => "header is invalid",
            Self::NoImage => "has content and no image verifies",
            Self::MarkChecksum => "checkpoint mark is invalid",
            Self::MarkAhead => "checkpoint mark names a newer image than the one loaded",
            Self::HeaderChecksum => "transaction header checksum is invalid",
            Self::Length => "transaction length is one no writer writes",
            Self::BodyChecksum => "transaction checksum is invalid",
            Self::FirstNumber => "first transaction does not follow the image",
            Self::Number => "transaction number is out of order",
            Self::Entry => "transaction holds octets that are not an entry",
            Self::DoesNotFit => "transaction holds an entry that does not fit the log",
            Self::Refused(detail) => detail,
            Self::Unread => "holds a transaction the replay was ended before",
            Self::TornTail => "ends inside a transaction",
            Self::Folded => "holds a transaction the image already holds",
            Self::Blank => "has no header",
            Self::MarkNotImage => "checkpoint mark is not the image's",
        }
    }
}

/// The damage a lenient replay found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    /// The first cause found. One that stops the walk comes before the
    /// mark's.
    pub cause: DamageCause,
    /// Where: the offset of the transaction the walk stopped at, or of the
    /// part at fault.
    pub offset: usize,
    /// How many transactions after that point pass both checksums and are
    /// numbered above the last one replayed, by no more than the journal's
    /// octets could hold transactions.
    pub later_transactions: u64,
}

/// What a lenient replay came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replayed {
    /// What the journal starts with.
    pub head: Head,
    /// The checkpoint mark. One below the image's generation, with nothing
    /// replayed, is a checkpoint cut short after its image.
    pub mark: MarkState,
    /// How many transactions were handed out and not refused.
    pub applied: u64,
    /// How many were stepped over because the image holds them.
    pub folded: u64,
    /// The number of the last transaction handed out and not refused; the
    /// image's generation when there was none.
    pub last_number: u64,
    /// The highest number that verifies anywhere in the journal: of a
    /// transaction replayed, of one found after damage, or the mark's
    /// generation. The next number handed to storage goes above it. A
    /// transaction found after damage counts only within reach: numbered
    /// no further above the last one replayed, or the mark's generation,
    /// than the journal's octets could hold transactions.
    pub highest_number: u64,
    /// Total_Record_Count as the replayed transactions leave it.
    pub replayed_record_count: u64,
    /// Total_Record_Count to go on from. It is `replayed_record_count`
    /// unless there is damage and the mark, or a transaction after the
    /// damage, shows numbers further on were given out: then it is the
    /// furthest of those, so none is given to another record.
    pub total_record_count: u64,
    /// For a [`Tail::TornWrite`] whose header verified: the furthest
    /// Total_Record_Count the entries readable at the start of the torn
    /// body carry, before the first octets that are not an entry, held to
    /// the same reach as the skip (the journal's octets after the mark
    /// divided by 13) forward of `replayed_record_count`. Those octets
    /// failed their checksum and none of them is applied: this is only how
    /// far a store that had acknowledged the transaction skips. It is
    /// `replayed_record_count` for every other tail, and for a torn write
    /// whose header failed, where there is nothing to read.
    pub torn_record_count: u64,
    /// The octets, from the start, that replayed or were stepped over:
    /// where a torn tail is cut. Never more than the journal's length.
    pub consumed: usize,
    /// How the walk ended.
    pub tail: Tail,
    /// The damage, if any. A bad or newer mark is damage that does not
    /// stop the walk, so it can come with any tail.
    pub damage: Option<Damage>,
}

impl Replayed {
    /// How many numbers the damage skips: how far `total_record_count`
    /// lies past `replayed_record_count` in `cycle`.
    pub const fn skipped(&self, cycle: SequenceCycle) -> u64 {
        cycle.distance(self.replayed_record_count, self.total_record_count)
    }
}

/// One transaction a replay hands out: its number and its entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transaction<'a> {
    number: u64,
    body: &'a [u8],
    offset: usize,
    length: usize,
}

impl<'a> Transaction<'a> {
    /// A transaction the search found whole at `offset`.
    pub(super) const fn found(number: u64, body: &'a [u8], offset: usize, length: usize) -> Self {
        Self {
            number,
            body,
            offset,
            length,
        }
    }

    /// The transaction's number.
    pub const fn number(&self) -> u64 {
        self.number
    }

    /// Its entries, in order. All of them apply, or none.
    pub fn entries(&self) -> Entries<'a> {
        Entries::new(self.body)
    }

    /// Where it starts in the journal.
    pub const fn offset(&self) -> usize {
        self.offset
    }

    /// The octets it takes there, header and trailer included.
    pub const fn encoded_len(&self) -> usize {
        self.length
    }
}

/// The counts replay keeps as entries go by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Counts {
    total_record_count: u64,
    buffer_size: u32,
    held: u32,
}

impl Counts {
    /// The counts after `entry`, or `None` when it doesn't fit them.
    fn after(mut self, entry: &Entry<'_>, cycle: SequenceCycle) -> Option<Self> {
        match entry {
            Entry::Append {
                sequence_number, ..
            } => {
                if cycle.next(self.total_record_count) != Some(*sequence_number) {
                    return None;
                }
                self.total_record_count = *sequence_number;
                // A full buffer drops its oldest record for the new one.
                self.held = self.held.saturating_add(1).min(self.buffer_size);
            }
            Entry::Replace {
                sequence_number, ..
            } => {
                // At or before the newest number, with a record held. A
                // log that has counted no record holds none, whatever the
                // caller's image says. Which numbers are held is the
                // caller's to check: a log that skipped numbers after
                // damage holds records further back than it holds
                // records, so the counts cannot tell.
                let back = cycle.distance(*sequence_number, self.total_record_count);
                if !cycle.holds(*sequence_number)
                    || !cycle.holds(self.total_record_count)
                    || self.held == 0
                    || back > cycle.last() / 2
                {
                    return None;
                }
            }
            Entry::Purge => self.held = 0,
            Entry::State(state) => {
                let in_cycle = |number: u64| number <= cycle.last();
                if state.total_record_count != self.total_record_count
                    || !in_cycle(state.last_notify_record)
                    || !in_cycle(state.records_since_notification_from)
                {
                    return None;
                }
                self.buffer_size = state.buffer_size;
                self.held = self.held.min(self.buffer_size);
            }
            Entry::Settings(_) | Entry::Receipt { .. } => {}
        }
        Some(self)
    }
}

/// Where a walk stopped for cause.
#[derive(Clone, Copy, Debug)]
struct Stop {
    cause: DamageCause,
    /// The offset of the transaction at fault.
    offset: usize,
    /// Where the search for later transactions starts.
    resume: usize,
}

/// What a walk was before its last transaction, to take a refusal back.
#[derive(Clone, Copy, Debug)]
struct Before {
    counts: Counts,
    last_number: u64,
    offset: usize,
}

/// The walk both replays share.
#[derive(Clone, Debug)]
struct Walk<'a> {
    journal: &'a [u8],
    cycle: SequenceCycle,
    strict: bool,
    head: Head,
    mark: MarkState,
    has_image: bool,
    generation: u64,
    /// Where the next transaction starts.
    offset: usize,
    last_number: u64,
    applied: u64,
    folded: u64,
    counts: Counts,
    before: Option<Before>,
    stop: Option<Stop>,
    tail: Option<Tail>,
    /// The count a torn last body's readable entries carry.
    torn_record_count: Option<u64>,
}

impl<'a> Walk<'a> {
    fn new(
        object: ObjectIdentifier,
        journal: &'a [u8],
        image: Option<Image>,
        cycle: SequenceCycle,
        strict: bool,
    ) -> Result<Self, PersistenceError> {
        let head = frame::read_head(journal, object)?;
        let start = image.unwrap_or(Image {
            generation: 0,
            total_record_count: 0,
            buffer_size: 0,
            held: 0,
        });
        let mut walk = Self {
            journal,
            cycle,
            strict,
            head: Head::Written,
            mark: MarkState::Zero,
            has_image: image.is_some(),
            generation: start.generation,
            offset: TRANSACTIONS_OFFSET.min(journal.len()),
            last_number: start.generation,
            applied: 0,
            folded: 0,
            counts: Counts {
                total_record_count: start.total_record_count,
                buffer_size: start.buffer_size,
                held: start.held.min(start.buffer_size),
            },
            before: None,
            stop: None,
            tail: None,
            torn_record_count: None,
        };
        match head {
            HeadRead::Written => walk.mark = frame::read_mark(journal),
            HeadRead::Blank => {
                walk.head = Head::Blank;
                walk.offset = 0;
                if strict {
                    walk.stop_at(DamageCause::Blank, 0, journal.len());
                } else {
                    walk.tail = Some(Tail::Clean);
                }
            }
            HeadRead::Bad => {
                // The mark has a checksum of its own, and can still move
                // the count; no transaction is replayed.
                walk.mark = frame::read_mark(journal);
                let resume = walk.offset;
                walk.offset = 0;
                walk.stop_at(DamageCause::Header, 0, resume);
            }
        }
        if strict && walk.stop.is_none() {
            let of_image = MarkState::At(Mark {
                generation: start.generation,
                total_record_count: start.total_record_count,
            });
            if walk.mark != of_image {
                walk.stop_at(DamageCause::MarkNotImage, super::MARK_OFFSET, journal.len());
            }
        }
        Ok(walk)
    }

    fn stop_at(&mut self, cause: DamageCause, offset: usize, resume: usize) {
        self.stop = Some(Stop {
            cause,
            offset,
            resume,
        });
        self.tail = Some(Tail::Damaged);
    }

    /// End at a torn tail, which a strict replay refuses.
    fn torn(&mut self) {
        if self.strict {
            self.stop_at(DamageCause::TornTail, self.offset, self.journal.len());
        } else {
            self.tail = Some(Tail::Torn);
        }
    }

    /// End at a transaction torn as it was written, which a strict replay
    /// refuses like any torn tail.
    fn torn_write(&mut self) {
        if self.strict {
            self.torn();
        } else {
            self.tail = Some(Tail::TornWrite);
        }
    }

    /// The next transaction that follows on, or `None` at the end, at a
    /// torn tail or at damage. The one handed out before can no longer be
    /// refused.
    fn next(&mut self) -> Option<Transaction<'a>> {
        self.before = None;
        loop {
            if self.tail.is_some() {
                return None;
            }
            let offset = self.offset;
            let journal: &'a [u8] = self.journal;
            let rest = journal.get(offset..).unwrap_or_default();
            if rest.is_empty() {
                self.tail = Some(Tail::Clean);
                return None;
            }
            let after = |length: usize| offset.saturating_add(length);
            // Each test of the whole remainder below ends the walk, so the
            // walk reads each octet a bounded number of times.
            let (number, body, length) = match frame::read_transaction(rest) {
                Framed::Whole {
                    number,
                    body,
                    length,
                } => (number, body, length),
                Framed::NoHeader => {
                    if is_all(rest, 0xff) {
                        self.tail = Some(Tail::Clean);
                    } else if rest.len() < super::TRANSACTION_HEADER_LEN || is_all(rest, 0) {
                        self.torn();
                    } else {
                        // A header's worth of something, and nothing
                        // written after it: it was being written when the
                        // power went.
                        let beyond = rest
                            .get(super::TRANSACTION_HEADER_LEN..)
                            .unwrap_or_default();
                        if is_all(beyond, 0) || is_all(beyond, 0xff) {
                            self.torn_write();
                        } else {
                            self.stop_at(DamageCause::HeaderChecksum, offset, after(1));
                        }
                    }
                    return None;
                }
                Framed::BadLength => {
                    self.stop_at(DamageCause::Length, offset, after(1));
                    return None;
                }
                Framed::Short => {
                    self.torn();
                    return None;
                }
                Framed::BadBody { length, body } => {
                    // Nothing written after it: it was being written when
                    // the power went.
                    let beyond = rest.get(length..).unwrap_or_default();
                    if !is_all(beyond, 0) && !is_all(beyond, 0xff) {
                        self.stop_at(DamageCause::BodyChecksum, offset, after(length));
                    } else {
                        // Unverified octets, read once and never applied.
                        self.torn_record_count = Some(search::torn_record_count(
                            journal,
                            body,
                            self.counts.total_record_count,
                            self.cycle,
                        ));
                        self.torn_write();
                    }
                    return None;
                }
            };
            if !self.has_image {
                self.stop_at(DamageCause::NoImage, offset, offset);
                return None;
            }
            if self.applied == 0 && number <= self.generation {
                if self.strict {
                    self.stop_at(DamageCause::Folded, offset, offset);
                    return None;
                }
                self.folded = self.folded.saturating_add(1);
                self.offset = after(length);
                continue;
            }
            if self.last_number.checked_add(1) != Some(number) {
                let cause = if self.applied == 0 {
                    DamageCause::FirstNumber
                } else {
                    DamageCause::Number
                };
                self.stop_at(cause, offset, offset);
                return None;
            }
            if !entry::well_formed(body) {
                self.stop_at(DamageCause::Entry, offset, offset);
                return None;
            }
            let counts = Entries::new(body).try_fold(self.counts, |counts, entry| {
                counts.after(&entry, self.cycle)
            });
            let Some(counts) = counts else {
                self.stop_at(DamageCause::DoesNotFit, offset, offset);
                return None;
            };
            self.before = Some(Before {
                counts: self.counts,
                last_number: self.last_number,
                offset,
            });
            self.counts = counts;
            self.last_number = number;
            self.applied = self.applied.saturating_add(1);
            self.offset = after(length);
            return Some(Transaction {
                number,
                body,
                offset,
                length,
            });
        }
    }

    /// Take back the transaction the last call of `next` handed out: it is
    /// damage, and the walk ends before it. Nothing to take back (that call
    /// returned `None`, or the transaction is already refused) is nothing
    /// done, and what ended the walk stands.
    fn refuse(&mut self, cause: DamageCause) {
        let Some(before) = self.before.take() else {
            return;
        };
        self.counts = before.counts;
        self.last_number = before.last_number;
        self.applied = self.applied.saturating_sub(1);
        self.offset = before.offset;
        self.stop_at(cause, before.offset, before.offset);
    }

    /// End a walk the caller left early. The outcome must cover what was
    /// handed out and no more, so a transaction still to come is refused
    /// as [`DamageCause::Unread`], as if the caller had refused it.
    fn close(&mut self) {
        if self.next().is_some() {
            self.refuse(DamageCause::Unread);
        }
    }
}

/// A start's replay of a journal: everything that verifies and follows on
/// from the image is handed out, and the rest is reported.
///
/// ```
/// use bacnet_objects::snapshot::journal::{
///     Entry, Image, LenientReplay, Mark, SequenceCycle, Tail, TransactionBuilder, new_journal,
/// };
/// use bacnet_types::enums::ObjectType;
/// use bacnet_types::primitives::ObjectIdentifier;
///
/// let log = ObjectIdentifier::new(ObjectType::TREND_LOG, 1)?;
/// // The journal after image 1 (an empty log): two records in one
/// // transaction, and the start of another the power failed in.
/// let mut journal = new_journal(log).to_vec();
/// let mark = Mark { generation: 1, total_record_count: 0 };
/// journal[18..42].copy_from_slice(&mark.encode()?);
/// let mut transaction = TransactionBuilder::after(journal, 2);
/// transaction.push(&Entry::Append { sequence_number: 1, record: &[0x0e, 0x0f] })?;
/// transaction.push(&Entry::Append { sequence_number: 2, record: &[0x0e, 0x0f] })?;
/// let mut journal = transaction.finish()?;
/// let whole = journal.len();
/// journal.extend_from_slice(&[0, 0, 0, 9]);
///
/// let image = Image { generation: 1, total_record_count: 0, buffer_size: 100, held: 0 };
/// let mut replay = LenientReplay::new(log, &journal, Some(image), SequenceCycle::Unsigned32)?;
/// let mut records = 0;
/// while let Some(transaction) = replay.next_transaction() {
///     records += transaction.entries().count();
/// }
/// let replayed = replay.finish();
/// assert_eq!(records, 2);
/// assert_eq!((replayed.tail, replayed.consumed), (Tail::Torn, whole));
/// assert_eq!((replayed.last_number, replayed.total_record_count), (2, 2));
/// assert_eq!(replayed.damage, None);
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[derive(Clone, Debug)]
pub struct LenientReplay<'a>(Walk<'a>);

impl<'a> LenientReplay<'a> {
    /// Start replaying `object`'s `journal` onto `image`, the image the
    /// start chose, or onto an empty log when none verified (`None`), in
    /// which case nothing is replayed and any content is damage.
    ///
    /// Refuses only a sound journal that is not this build's to replay:
    /// another version ([`UnknownVersion`]) or another object's
    /// ([`OtherObject`]). Everything else is an outcome.
    ///
    /// [`UnknownVersion`]: crate::snapshot::PersistenceErrorKind::UnknownVersion
    /// [`OtherObject`]: crate::snapshot::PersistenceErrorKind::OtherObject
    pub fn new(
        object: ObjectIdentifier,
        journal: &'a [u8],
        image: Option<Image>,
        cycle: SequenceCycle,
    ) -> Result<Self, PersistenceError> {
        Walk::new(object, journal, image, cycle, false).map(Self)
    }

    /// The next transaction to apply, or `None` once the walk has ended.
    /// Its entries fit the counts; the caller checks what needs the
    /// records, and calls [`refuse`](Self::refuse) before applying any of
    /// it if an entry doesn't fit.
    pub fn next_transaction(&mut self) -> Option<Transaction<'a>> {
        self.0.next()
    }

    /// Refuse the transaction just handed out: it is damage, the walk ends
    /// before it, and it counts among the later transactions that verify.
    /// It does nothing unless the last call of
    /// [`next_transaction`](Self::next_transaction) returned a transaction
    /// not yet refused: an earlier one can't be taken back.
    ///
    /// `detail` is a fixed label for the outcome. The caller has the
    /// decoder's own error in hand where it refuses, and logs it there.
    pub fn refuse(&mut self, detail: &'static str) {
        self.0.refuse(DamageCause::Refused(detail));
    }

    /// The outcome, for what was handed out and no more. Finishing before
    /// [`next_transaction`](Self::next_transaction) returned `None`, with a
    /// transaction still to come, refuses that transaction: the outcome is
    /// damage ([`DamageCause::Unread`]) from there, so a caller that stops
    /// early is never told of state it didn't build.
    pub fn finish(mut self) -> Replayed {
        self.0.close();
        let walk = self.0;
        let replayed_record_count = walk.counts.total_record_count;
        let mut highest_number = walk.last_number.max(walk.generation);
        let mark_content = walk.mark != MarkState::Zero;
        let ahead = match walk.mark {
            MarkState::At(mark) if mark.generation > walk.generation => Some(mark),
            _ => None,
        };
        if let MarkState::At(mark) = walk.mark {
            highest_number = highest_number.max(mark.generation);
        }
        let mut damage = match walk.stop {
            Some(stop) => Some(Damage {
                cause: stop.cause,
                offset: stop.offset,
                later_transactions: 0,
            }),
            None => {
                let cause = if !walk.has_image && mark_content {
                    Some(DamageCause::NoImage)
                } else if walk.mark == MarkState::Bad {
                    Some(DamageCause::MarkChecksum)
                } else if ahead.is_some() {
                    Some(DamageCause::MarkAhead)
                } else {
                    None
                };
                cause.map(|cause| Damage {
                    cause,
                    offset: super::MARK_OFFSET,
                    later_transactions: 0,
                })
            }
        };
        let mut total_record_count = replayed_record_count;
        if let Some(damage) = &mut damage {
            // A mark for an image past the last transaction replayed holds
            // a count at or past the one replayed.
            let mut base = replayed_record_count;
            if let Some(mark) = walk.mark_past(walk.last_number)
                && walk.cycle.holds(mark.total_record_count)
            {
                base = mark.total_record_count;
            }
            let found = match walk.stop {
                Some(stop) => search::later(
                    walk.journal,
                    stop.resume,
                    walk.last_number,
                    highest_number,
                    base,
                    walk.cycle,
                ),
                None => search::Found::none(base),
            };
            damage.later_transactions = found.transactions;
            highest_number = highest_number.max(found.highest_number);
            total_record_count = found.total_record_count;
        }
        Replayed {
            head: walk.head,
            mark: walk.mark,
            applied: walk.applied,
            folded: walk.folded,
            last_number: walk.last_number,
            highest_number,
            replayed_record_count,
            total_record_count,
            torn_record_count: walk.torn_record_count.unwrap_or(replayed_record_count),
            consumed: walk.offset.min(walk.journal.len()),
            tail: walk.tail.unwrap_or(Tail::Clean),
            damage,
        }
    }
}

impl<'a> Iterator for LenientReplay<'a> {
    type Item = Transaction<'a>;

    fn next(&mut self) -> Option<Transaction<'a>> {
        self.next_transaction()
    }
}

impl Walk<'_> {
    /// The mark, if it verifies and names a generation above `number`.
    fn mark_past(&self, number: u64) -> Option<Mark> {
        match self.mark {
            MarkState::At(mark) if mark.generation > number => Some(mark),
            _ => None,
        }
    }
}

/// A checkpoint's replay of a journal onto the image it follows: the same
/// walk as [`LenientReplay`], where nothing is stepped over, cut off or
/// passed by. The journal must have its header, the image's mark, and
/// transactions numbered one above another from the image's generation,
/// ending at the file's end or an all-0xFF remainder.
#[derive(Clone, Debug)]
pub struct StrictReplay<'a>(Walk<'a>);

impl<'a> StrictReplay<'a> {
    /// Start replaying `object`'s `journal` onto `image`. Refuses what
    /// [`LenientReplay::new`] refuses; every other fault ends the walk and
    /// is [`finish`](Self::finish)'s to report.
    pub fn new(
        object: ObjectIdentifier,
        journal: &'a [u8],
        image: Image,
        cycle: SequenceCycle,
    ) -> Result<Self, PersistenceError> {
        Walk::new(object, journal, Some(image), cycle, true).map(Self)
    }

    /// The next transaction to apply, or `None` once the walk has ended,
    /// at the journal's end or at a fault.
    pub fn next_transaction(&mut self) -> Option<Transaction<'a>> {
        self.0.next()
    }

    /// Refuse the transaction just handed out: the replay fails. As for
    /// [`LenientReplay::refuse`], only the last call's transaction can be
    /// refused.
    pub fn refuse(&mut self, detail: &'static str) {
        self.0.refuse(DamageCause::Refused(detail));
    }

    /// Whether the journal replayed whole and came to exactly
    /// `last_number`, the last transaction handed to storage, and
    /// `total_record_count`. Anything else is refused as damage: the
    /// checkpoint must not write an image from it. So is finishing with a
    /// transaction still to hand out.
    pub fn finish(
        mut self,
        last_number: u64,
        total_record_count: u64,
    ) -> Result<(), PersistenceError> {
        self.0.close();
        let walk = self.0;
        let fault = if let Some(stop) = walk.stop {
            Some(stop.cause.detail())
        } else if walk.last_number != last_number {
            Some("does not end at the last transaction written")
        } else if walk.counts.total_record_count != total_record_count {
            Some("does not come to the log's Total_Record_Count")
        } else {
            None
        };
        match fault {
            Some(detail) => Err(crate::snapshot::damaged(detail).in_format(WHAT)),
            None => Ok(()),
        }
    }
}

impl<'a> Iterator for StrictReplay<'a> {
    type Item = Transaction<'a>;

    fn next(&mut self) -> Option<Transaction<'a>> {
        self.next_transaction()
    }
}
