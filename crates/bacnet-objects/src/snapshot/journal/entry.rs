//! The entries of a transaction's body: a kind octet and its payload each.

use crate::prelude::*;

use super::{MAX_RECORD_LEN, PersistenceError, refused};
use crate::audit::MAX_AUDIT_RECEIPT_KEY_BYTES;

const APPEND: u8 = 1;
const REPLACE: u8 = 2;
const PURGE: u8 = 3;
const STATE: u8 = 4;
const SETTINGS: u8 = 5;
const RECEIPT: u8 = 6;

/// The octets of a State entry's payload.
const STATE_LEN: usize = 4 + 1 + 8 + 8 + 8 + 4;
const ENABLE: u8 = 1 << 0;
const STOP_WHEN_FULL: u8 = 1 << 1;

/// The fewest octets an entry carrying a sequence number takes: an Append
/// or Replace of an empty record. It bounds how many numbers a run of
/// octets can account for.
pub(super) const MIN_SEQUENCED_ENTRY_LEN: usize = 1 + 8 + 4;

/// One change to a log, as a transaction carries it. The octets an entry
/// borrows are the journal's own, or the caller's while building one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Entry<'a> {
    /// A record added under `sequence_number`, the value Total_Record_Count
    /// takes with it. A full buffer drops its oldest record to take it.
    Append {
        /// The record's number.
        sequence_number: u64,
        /// The record's Clause 21 encoding, as the image holds it.
        record: &'a [u8],
    },
    /// The record held under `sequence_number` replaced: an Audit Log's
    /// merge of the other side's notification into a stored record.
    Replace {
        /// The number of the record replaced.
        sequence_number: u64,
        /// The record that takes its place, encoded as for an Append.
        record: &'a [u8],
    },
    /// Every held record dropped. Total_Record_Count stays.
    Purge,
    /// The counts and switches of the log, after a change to any of them.
    State(LogState),
    /// Everything else the image holds outside its records, encoded as the
    /// image encodes it.
    Settings(&'a [u8]),
    /// One completed confirmed receipt of an Audit Log.
    Receipt {
        /// When the request completed, in Unix milliseconds.
        completed_at_unix_millis: u64,
        /// The request's key: at least one octet.
        key: &'a [u8],
    },
}

/// The payload of [`Entry::State`]. An Audit Log, which has no
/// Stop_When_Full and no BUFFER_READY counts, leaves those zero.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LogState {
    /// Buffer_Size.
    pub buffer_size: u32,
    /// Enable.
    pub log_enable: bool,
    /// Stop_When_Full.
    pub stop_when_full: bool,
    /// Total_Record_Count. A State entry never moves it: replay refuses
    /// one whose count differs from the count the entries before it reach.
    pub total_record_count: u64,
    /// Last_Notify_Record.
    pub last_notify_record: u64,
    /// The Total_Record_Count that Records_Since_Notification counts from.
    pub records_since_notification_from: u64,
    /// Notification_Threshold.
    pub notification_threshold: u32,
}

impl Entry<'_> {
    /// The octets this entry takes in a body, or why the format can't keep
    /// it.
    pub(super) fn checked_len(&self) -> Result<usize, PersistenceError> {
        let payload = match self {
            Self::Append {
                sequence_number,
                record,
            }
            | Self::Replace {
                sequence_number,
                record,
            } => {
                if *sequence_number == 0 {
                    return Err(refused("record is numbered 0"));
                }
                if record.len() > MAX_RECORD_LEN {
                    return Err(refused("record exceeds the record cap"));
                }
                (8usize + 4).saturating_add(record.len())
            }
            Self::Purge => 0,
            Self::State(_) => STATE_LEN,
            Self::Settings(settings) => {
                if settings.len() > MAX_RECORD_LEN {
                    return Err(refused("settings exceed the record cap"));
                }
                4usize.saturating_add(settings.len())
            }
            Self::Receipt { key, .. } => {
                if key.is_empty() {
                    return Err(refused("receipt key is empty"));
                }
                if key.len() > MAX_AUDIT_RECEIPT_KEY_BYTES {
                    return Err(refused("receipt key exceeds its cap"));
                }
                (8usize + 4).saturating_add(key.len())
            }
        };
        Ok(payload.saturating_add(1))
    }

    /// Append this entry's octets. [`checked_len`](Self::checked_len) has
    /// passed it, so every length fits its four octets.
    pub(super) fn put(&self, out: &mut Vec<u8>) {
        let put_octets = |out: &mut Vec<u8>, octets: &[u8]| {
            let length = u32::try_from(octets.len()).unwrap_or(u32::MAX);
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(octets);
        };
        match self {
            Self::Append {
                sequence_number,
                record,
            }
            | Self::Replace {
                sequence_number,
                record,
            } => {
                out.push(match self {
                    Self::Append { .. } => APPEND,
                    _ => REPLACE,
                });
                out.extend_from_slice(&sequence_number.to_be_bytes());
                put_octets(out, record);
            }
            Self::Purge => out.push(PURGE),
            Self::State(state) => {
                out.push(STATE);
                out.extend_from_slice(&state.buffer_size.to_be_bytes());
                let enable = if state.log_enable { ENABLE } else { 0 };
                let stop = if state.stop_when_full {
                    STOP_WHEN_FULL
                } else {
                    0
                };
                out.push(enable | stop);
                out.extend_from_slice(&state.total_record_count.to_be_bytes());
                out.extend_from_slice(&state.last_notify_record.to_be_bytes());
                out.extend_from_slice(&state.records_since_notification_from.to_be_bytes());
                out.extend_from_slice(&state.notification_threshold.to_be_bytes());
            }
            Self::Settings(settings) => {
                out.push(SETTINGS);
                put_octets(out, settings);
            }
            Self::Receipt {
                completed_at_unix_millis,
                key,
            } => {
                out.push(RECEIPT);
                out.extend_from_slice(&completed_at_unix_millis.to_be_bytes());
                put_octets(out, key);
            }
        }
    }
}

/// What is left of a body, read front to back. Every read checks the
/// octets are there before it takes them.
#[derive(Clone, Copy, Debug)]
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        let (first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(*first)
    }

    fn u32(&mut self) -> Option<u32> {
        let (field, rest) = self.0.split_first_chunk::<4>()?;
        self.0 = rest;
        Some(u32::from_be_bytes(*field))
    }

    fn u64(&mut self) -> Option<u64> {
        let (field, rest) = self.0.split_first_chunk::<8>()?;
        self.0 = rest;
        Some(u64::from_be_bytes(*field))
    }

    /// A four-octet length of at most `cap`, then that many octets. The
    /// length is compared with the cap and with what is left before
    /// anything is taken.
    fn octets(&mut self, cap: usize) -> Option<&'a [u8]> {
        let length = usize::try_from(self.u32()?).ok()?;
        if length > cap {
            return None;
        }
        self.take(length)
    }

    /// The entry at the front, or `None` for octets that aren't one: an
    /// unknown kind, a length past its cap or past the body, unknown flag
    /// bits, an empty receipt key.
    fn entry(&mut self) -> Option<Entry<'a>> {
        Some(match self.u8()? {
            APPEND => Entry::Append {
                sequence_number: self.u64()?,
                record: self.octets(MAX_RECORD_LEN)?,
            },
            REPLACE => Entry::Replace {
                sequence_number: self.u64()?,
                record: self.octets(MAX_RECORD_LEN)?,
            },
            PURGE => Entry::Purge,
            STATE => {
                let buffer_size = self.u32()?;
                let flags = self.u8()?;
                if flags & !(ENABLE | STOP_WHEN_FULL) != 0 {
                    return None;
                }
                Entry::State(LogState {
                    buffer_size,
                    log_enable: flags & ENABLE != 0,
                    stop_when_full: flags & STOP_WHEN_FULL != 0,
                    total_record_count: self.u64()?,
                    last_notify_record: self.u64()?,
                    records_since_notification_from: self.u64()?,
                    notification_threshold: self.u32()?,
                })
            }
            SETTINGS => Entry::Settings(self.octets(MAX_RECORD_LEN)?),
            RECEIPT => {
                let completed_at_unix_millis = self.u64()?;
                let key = self.octets(MAX_AUDIT_RECEIPT_KEY_BYTES)?;
                if key.is_empty() {
                    return None;
                }
                Entry::Receipt {
                    completed_at_unix_millis,
                    key,
                }
            }
            _ => return None,
        })
    }
}

/// The entries of one transaction's body, in order. Replay hands out only
/// bodies it has read through, so every entry is there; over any other
/// octets the iterator ends at the first that isn't an entry.
#[derive(Clone, Debug)]
pub struct Entries<'a>(Reader<'a>);

impl<'a> Entries<'a> {
    pub(super) fn new(body: &'a [u8]) -> Self {
        Self(Reader(body))
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Entry<'a>;

    fn next(&mut self) -> Option<Entry<'a>> {
        if self.0.0.is_empty() {
            return None;
        }
        let entry = self.0.entry();
        if entry.is_none() {
            // Not an entry: nothing after it can be trusted either.
            self.0 = Reader(&[]);
        }
        entry
    }
}

/// Whether `body` is one or more entries and nothing else.
pub(super) fn well_formed(body: &[u8]) -> bool {
    let mut reader = Reader(body);
    if body.is_empty() {
        return false;
    }
    while !reader.0.is_empty() {
        if reader.entry().is_none() {
            return false;
        }
    }
    true
}
