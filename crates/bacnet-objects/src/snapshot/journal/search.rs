//! The search past damage: which transactions after it still verify, and
//! how far the numbers they carry say Total_Record_Count had gone.

use super::entry::{Entries, Entry, MIN_SEQUENCED_ENTRY_LEN};
use super::frame::{self, Framed};
use super::replay::Transaction;
use super::{
    MAX_BODY_LEN, SequenceCycle, TRANSACTION_HEADER_LEN, TRANSACTION_TRAILER_LEN,
    TRANSACTIONS_OFFSET,
};

/// The octets of the smallest transaction: a header, a one-octet body (a
/// Purge) and the trailer.
const MIN_TRANSACTION_LEN: usize = TRANSACTION_HEADER_LEN + 1 + TRANSACTION_TRAILER_LEN;

/// What the search found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Found {
    /// Transactions that pass both checksums and are numbered above the
    /// last one replayed, within reach of it.
    pub(super) transactions: u64,
    /// The highest of their numbers; zero for none.
    pub(super) highest_number: u64,
    /// The count to go on from: the furthest forward of the count given
    /// and the sequence numbers those transactions carry.
    pub(super) total_record_count: u64,
}

impl Found {
    /// Nothing found: the count stays `count`.
    pub(super) const fn none(count: u64) -> Self {
        Self {
            transactions: 0,
            highest_number: 0,
            total_record_count: count,
        }
    }
}

/// Search `journal` from `from` for transactions numbered above
/// `last_number`, and move `count` to the furthest sequence number they
/// carry.
///
/// Where a header failed its checksum the search reads on one octet at a
/// time, through octets a peer chose: a record's contents. Those can spell
/// a whole transaction, checksums included, since the checksum is no
/// secret. So a number is believed only as far as the file could have
/// taken it: a transaction counts when it is numbered no more than the
/// transactions the journal's octets could hold above `number_base`, the
/// higher of the last number replayed and a verified mark's generation.
/// One numbered past that is stepped over and counts for nothing, so no
/// record's contents can put the highest number at the end of its range.
///
/// One pass. A header that verifies is believed: its transaction is read
/// whole and the search goes on after it, whether or not the body's
/// checksum passes, so no octet is summed more than once as part of a
/// body. Anywhere else the search moves one octet on; a position whose
/// first octets can't be a body length under the cap costs no checksum.
///
/// "Furthest" is by forward distance round the cycle from `count`, and a
/// number counts only when it lies no further than the records the
/// journal's octets could hold: a leftover from before the image, which
/// would read as almost a whole cycle ahead, never moves the count.
pub(super) fn later(
    journal: &[u8],
    from: usize,
    last_number: u64,
    number_base: u64,
    count: u64,
    cycle: SequenceCycle,
) -> Found {
    let mut found = Found::none(count);
    let after_mark = journal.len().saturating_sub(TRANSACTIONS_OFFSET);
    let most = u64::try_from(after_mark / MIN_TRANSACTION_LEN).unwrap_or(u64::MAX);
    let number_bound = number_base.max(last_number).saturating_add(most);
    let reach = reach(journal);
    let mut furthest = 0u64;
    let mut at = from;
    while let Some(rest) = journal.get(at..)
        && rest.len() > TRANSACTION_HEADER_LEN
    {
        let length = if plausible(rest) {
            match frame::read_transaction(rest) {
                Framed::Whole {
                    number,
                    body,
                    length,
                } => {
                    if number > last_number && number <= number_bound {
                        found.transactions = found.transactions.saturating_add(1);
                        found.highest_number = found.highest_number.max(number);
                        if let Some((distance, carried)) =
                            furthest_carried(body, count, reach, furthest, cycle)
                        {
                            furthest = distance;
                            found.total_record_count = carried;
                        }
                    }
                    length
                }
                Framed::BadBody { length, .. } => length,
                Framed::NoHeader | Framed::BadLength | Framed::Short => 1,
            }
        } else {
            1
        };
        at = at.saturating_add(length);
    }
    found
}

/// Every transaction in a journal's octets, from an offset on, whose two
/// checksums pass, wherever it starts: what a store looks through after
/// damage for something only a later transaction can tell it. See
/// [`transactions_after`].
#[derive(Clone, Debug)]
pub struct TransactionsAfter<'a> {
    journal: &'a [u8],
    at: usize,
}

/// The transactions in `journal` at or after `from` that pass both
/// checksums, in file order, stepping as the search past damage does: a
/// header that verifies is believed and its transaction stepped over
/// whole, and elsewhere the walk moves one octet on. Nothing here says a
/// transaction follows on from the one before, and octets a peer chose (a
/// record's contents) can spell one: use it for evidence, never to apply.
/// Allocates nothing.
pub fn transactions_after(journal: &[u8], from: usize) -> TransactionsAfter<'_> {
    TransactionsAfter { journal, at: from }
}

impl<'a> Iterator for TransactionsAfter<'a> {
    type Item = Transaction<'a>;

    fn next(&mut self) -> Option<Transaction<'a>> {
        let journal: &'a [u8] = self.journal;
        while let Some(rest) = journal.get(self.at..)
            && rest.len() > TRANSACTION_HEADER_LEN
        {
            let offset = self.at;
            let (length, found) = if plausible(rest) {
                match frame::read_transaction(rest) {
                    Framed::Whole {
                        number,
                        body,
                        length,
                    } => (
                        length,
                        Some(Transaction::found(number, body, offset, length)),
                    ),
                    Framed::BadBody { length, .. } => (length, None),
                    Framed::NoHeader | Framed::BadLength | Framed::Short => (1, None),
                }
            } else {
                (1, None)
            };
            self.at = offset.saturating_add(length);
            if found.is_some() {
                return found;
            }
        }
        None
    }
}

/// How many record numbers `journal`'s octets could account for: an Append
/// or Replace takes at least thirteen octets, so no more than the octets
/// after the mark divided by that.
fn reach(journal: &[u8]) -> u64 {
    let room = journal.len().saturating_sub(TRANSACTIONS_OFFSET) / MIN_SEQUENCED_ENTRY_LEN;
    u64::try_from(room).unwrap_or(u64::MAX)
}

/// The number, among those the entries at the start of `body` carry, that
/// lies furthest forward of `count` round the cycle: further than `beyond`
/// and no further than `reach`. With it, its distance. `body` need not be
/// a run of entries: reading stops at the first octets that are not one.
fn furthest_carried(
    body: &[u8],
    count: u64,
    reach: u64,
    beyond: u64,
    cycle: SequenceCycle,
) -> Option<(u64, u64)> {
    let mut furthest = None;
    let mut beyond = beyond;
    for entry in Entries::new(body) {
        let Some(carried) = sequence_number(&entry) else {
            continue;
        };
        let distance = cycle.distance(count, carried);
        if distance <= reach && distance > beyond {
            beyond = distance;
            furthest = Some((distance, carried));
        }
    }
    furthest
}

/// How far the entries readable at the start of `body`, the body of a last
/// transaction whose checksum failed, say Total_Record_Count had gone from
/// `count`: the furthest number they carry within the journal's reach, or
/// `count` when they carry none. The octets are unverified, so this is a
/// bound for skipping numbers and nothing to apply.
pub(super) fn torn_record_count(
    journal: &[u8],
    body: &[u8],
    count: u64,
    cycle: SequenceCycle,
) -> u64 {
    furthest_carried(body, count, reach(journal), 0, cycle).map_or(count, |(_, carried)| carried)
}

/// Whether `rest` can start with the length of a body: four octets, big
/// end first, naming 1 to the body cap. Most positions in a file fail this
/// without a checksum being taken.
fn plausible(rest: &[u8]) -> bool {
    rest.first_chunk::<4>().is_some_and(|length| {
        let length = u32::from_be_bytes(*length);
        length != 0 && usize::try_from(length).is_ok_and(|length| length <= MAX_BODY_LEN)
    })
}

/// The sequence number `entry` shows the log had reached, if it carries
/// one.
fn sequence_number(entry: &Entry<'_>) -> Option<u64> {
    match entry {
        Entry::Append {
            sequence_number, ..
        }
        | Entry::Replace {
            sequence_number, ..
        } => Some(*sequence_number),
        Entry::State(state) => Some(state.total_record_count),
        Entry::Purge | Entry::Settings(_) | Entry::Receipt { .. } => None,
    }
}
