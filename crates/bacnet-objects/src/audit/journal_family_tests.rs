//! The Audit Log's journal entries against the log's own changes (#2921
//! part 2, PR 5c): what replay makes of each entry is what the log makes
//! of the change the entry stands for, and a transaction with an entry
//! that does not fit changes nothing.
//!
//! Each change is made to a snapshot by a model of the change as 0.16 made
//! it in place ([`append_record`], [`apply_change`]), written here as the
//! entries of one transaction, and read back through [`recover`] from a
//! version 5 image and the journal. The log itself now takes each change
//! through the same applier a replay runs, so the model is what keeps the
//! applier honest.

use bacnet_types::bitstring::LogStatus;
use bacnet_types::constructed::{
    BACnetAuditLogDatum, BACnetAuditLogRecord, BACnetAuditLogRecordResult,
};
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bytes::BytesMut;

use super::buffer::Timestamp;
use super::persistence::codec;
use super::staging::StagedChange;
use super::{
    AuditLogSnapshot, CompletedAuditReceipt, MAX_AUDIT_RECORDS, insert_receipt, log_enable_record,
};
use crate::log_persistence::store::audit::encode_settings;
use crate::snapshot::audit_log::{encode_journaled, recover};
use crate::snapshot::journal::{
    Entry, LogState, MARK_OFFSET, Mark, TransactionBuilder, new_journal,
};

/// A record appended as 0.16 appended one: numbered on from the count,
/// the oldest pushed out of a full buffer, only counted by a buffer of no
/// size.
fn append_record(snapshot: &mut AuditLogSnapshot, record: BACnetAuditLogRecord) -> u64 {
    let sequence_number = if snapshot.total_record_count == u64::MAX {
        1
    } else {
        snapshot.total_record_count + 1
    };
    snapshot.total_record_count = sequence_number;
    if snapshot.capacity != 0 {
        if snapshot.records.len() >= snapshot.capacity as usize {
            snapshot.records.remove(0);
        }
        snapshot.records.push(BACnetAuditLogRecordResult {
            sequence_number,
            record,
        });
    }
    sequence_number
}

/// `change` made as 0.16 made it: a smaller size keeps the newest
/// records, an Enable change and a purge append a status record.
fn apply_change(
    snapshot: &mut AuditLogSnapshot,
    change: &StagedChange,
    timestamp: Option<Timestamp>,
) -> Result<(), &'static str> {
    match *change {
        StagedChange::LogEnable(log_enable) => {
            let timestamp = timestamp.ok_or("no clock")?;
            snapshot.log_enable = log_enable;
            append_record(snapshot, log_enable_record(timestamp, log_enable));
        }
        StagedChange::BufferSize(size) => {
            let dropped = snapshot.records.len().saturating_sub(size as usize);
            snapshot.records.drain(..dropped);
            snapshot.capacity = size;
        }
        StagedChange::Description(ref text) => snapshot.description = Some(text.clone()),
        StagedChange::Purge => {
            let timestamp = timestamp.ok_or("no clock")?;
            snapshot.records.clear();
            let mut status = LogStatus::BUFFER_PURGED;
            status.set(LogStatus::LOG_DISABLED, !snapshot.log_enable);
            append_record(
                snapshot,
                BACnetAuditLogRecord {
                    timestamp,
                    datum: BACnetAuditLogDatum::LogStatus(status),
                },
            );
        }
    }
    Ok(())
}

fn oid() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::AUDIT_LOG, 1).unwrap()
}

fn timestamp() -> Timestamp {
    (
        Date {
            year: 126,
            month: 12,
            day: 12,
            day_of_week: 6,
        },
        Time {
            hour: 9,
            minute: 30,
            second: 0,
            hundredths: 0,
        },
    )
}

fn record(seconds: f32) -> BACnetAuditLogRecord {
    BACnetAuditLogRecord {
        timestamp: timestamp(),
        datum: BACnetAuditLogDatum::TimeChange(seconds),
    }
}

fn encoded(record: &BACnetAuditLogRecord) -> Vec<u8> {
    let mut octets = BytesMut::new();
    codec::record_len(record, &mut octets).unwrap();
    octets.to_vec()
}

/// A log of three records' room that has counted 40 and holds one.
fn start() -> AuditLogSnapshot {
    let mut snapshot = AuditLogSnapshot {
        object_identifier: oid(),
        generation: 9,
        capacity: 3,
        log_enable: true,
        // Past 32 bits: an Audit Log's numbers are 64 bits wide.
        total_record_count: (1 << 32) + 39,
        records: Vec::new(),
        completed_receipts: Vec::new(),
        description: None,
    };
    append_record(&mut snapshot, record(0.5));
    snapshot
}

fn counts(state: &AuditLogSnapshot) -> LogState {
    LogState {
        buffer_size: state.capacity,
        log_enable: state.log_enable,
        total_record_count: state.total_record_count,
        ..LogState::default()
    }
}

/// An image and the journal that follows it.
struct Stored {
    image: Vec<u8>,
    journal: Vec<u8>,
    number: u64,
}

impl Stored {
    fn of(image: &AuditLogSnapshot) -> Self {
        let mut journal = new_journal(oid()).to_vec();
        let mark = Mark {
            generation: image.generation,
            total_record_count: image.total_record_count,
        };
        journal[MARK_OFFSET..].copy_from_slice(&mark.encode().unwrap());
        Self {
            image: encode_journaled(image).unwrap(),
            journal,
            number: image.generation,
        }
    }

    /// Append one transaction of `entries`.
    fn transaction(&mut self, entries: &[Entry<'_>]) {
        self.number += 1;
        let mut builder =
            TransactionBuilder::after(core::mem::take(&mut self.journal), self.number);
        for entry in entries {
            builder.push(entry).unwrap();
        }
        self.journal = builder.finish().unwrap();
    }

    /// What a start reads: the state, and whether it reports damage.
    fn read(&self) -> (AuditLogSnapshot, bool) {
        let read = recover(oid(), [Some(&self.image), None], &self.journal).unwrap();
        (read.snapshot.expect("an image"), read.damaged)
    }
}

/// The newest record `state` holds, as an Append entry's parts.
fn newest(state: &AuditLogSnapshot) -> (u64, Vec<u8>) {
    let held = state.records.last().expect("a record");
    (held.sequence_number, encoded(&held.record))
}

#[test]
fn each_entry_replays_to_what_the_log_makes_of_its_change() {
    let mut live = start();
    let mut stored = Stored::of(&live);
    let check = |stored: &Stored, live: &AuditLogSnapshot, what: &str| {
        assert_eq!(stored.read(), (live.clone(), false), "{what}");
    };
    check(&stored, &live, "nothing journaled");

    // Records, the third of which pushes the oldest out; a receipt with
    // them, as a confirmed batch stores one.
    for seconds in [1.5, 2.5, 3.5] {
        append_record(&mut live, record(seconds));
        let (sequence_number, octets) = newest(&live);
        stored.transaction(&[Entry::Append {
            sequence_number,
            record: &octets,
        }]);
        check(&stored, &live, "a record");
    }
    assert_eq!(live.records.len(), 3);
    let first = CompletedAuditReceipt::new(vec![1, 2, 3], 1_000).unwrap();
    insert_receipt(&mut live.completed_receipts, first).unwrap();
    append_record(&mut live, record(4.5));
    let (sequence_number, octets) = newest(&live);
    stored.transaction(&[
        Entry::Append {
            sequence_number,
            record: &octets,
        },
        Entry::Receipt {
            completed_at_unix_millis: 1_000,
            key: &[1, 2, 3],
        },
    ]);
    check(&stored, &live, "a confirmed batch");

    // The other side's notification merged into a stored record.
    live.records[1].record = record(-1.0);
    let merged = encoded(&live.records[1].record);
    stored.transaction(&[Entry::Replace {
        sequence_number: live.records[1].sequence_number,
        record: &merged,
    }]);
    check(&stored, &live, "a merge");

    // Enable off: the switch, then its status record.
    apply_change(
        &mut live,
        &StagedChange::LogEnable(false),
        Some(timestamp()),
    )
    .unwrap();
    let (sequence_number, octets) = newest(&live);
    let mut switched = counts(&live);
    switched.total_record_count = sequence_number - 1;
    stored.transaction(&[
        Entry::State(switched),
        Entry::Append {
            sequence_number,
            record: &octets,
        },
    ]);
    check(&stored, &live, "Enable off");

    // A smaller Buffer_Size keeps the newest; a larger one loses nothing;
    // both in one request, as a WritePropertyMultiple makes them.
    apply_change(&mut live, &StagedChange::BufferSize(1), None).unwrap();
    let shrunk = counts(&live);
    apply_change(&mut live, &StagedChange::BufferSize(4), None).unwrap();
    stored.transaction(&[Entry::State(shrunk), Entry::State(counts(&live))]);
    assert_eq!((live.capacity, live.records.len()), (4, 1));
    check(&stored, &live, "Buffer_Size down and up");

    // A written Description, then none.
    let text = String::from("north plant");
    apply_change(&mut live, &StagedChange::Description(text), None).unwrap();
    stored.transaction(&[Entry::Settings(&encode_settings(
        live.description.as_deref(),
    ))]);
    check(&stored, &live, "a Description");
    live.description = None;
    stored.transaction(&[Entry::Settings(&encode_settings(None))]);
    check(&stored, &live, "no Description");

    // The purge and its status record.
    apply_change(&mut live, &StagedChange::Purge, Some(timestamp())).unwrap();
    let (sequence_number, octets) = newest(&live);
    assert!(matches!(
        live.records[..],
        [ref only] if only.record.datum
            == BACnetAuditLogDatum::LogStatus(LogStatus::BUFFER_PURGED | LogStatus::LOG_DISABLED)
    ));
    stored.transaction(&[
        Entry::Purge,
        Entry::Append {
            sequence_number,
            record: &octets,
        },
    ]);
    check(&stored, &live, "a purge");

    // A receipt past the first one's retention drops it.
    let later = CompletedAuditReceipt::new(vec![9], 90_000).unwrap();
    insert_receipt(&mut live.completed_receipts, later).unwrap();
    assert_eq!(live.completed_receipts.len(), 1);
    stored.transaction(&[Entry::Receipt {
        completed_at_unix_millis: 90_000,
        key: &[9],
    }]);
    check(&stored, &live, "a later receipt");

    // A buffer of no size only counts.
    apply_change(&mut live, &StagedChange::BufferSize(0), None).unwrap();
    let emptied = counts(&live);
    append_record(&mut live, record(7.5));
    let unheld = encoded(&record(7.5));
    stored.transaction(&[
        Entry::State(emptied),
        Entry::Append {
            sequence_number: live.total_record_count,
            record: &unheld,
        },
    ]);
    assert_eq!(live.records.len(), 0);
    check(&stored, &live, "no size");
}

/// `got` with `want`'s Total_Record_Count, which damage moves on.
fn level(mut got: AuditLogSnapshot, want: &AuditLogSnapshot) -> AuditLogSnapshot {
    got.total_record_count = want.total_record_count;
    got
}

#[test]
fn a_transaction_with_an_entry_that_does_not_fit_changes_nothing() {
    let mut before = start();
    append_record(&mut before, record(1.5));
    let held = CompletedAuditReceipt::new(vec![7], 500).unwrap();
    insert_receipt(&mut before.completed_receipts, held).unwrap();
    before.description = Some(String::from("as found"));
    let next = before.total_record_count + 1;
    let octets = encoded(&record(9.5));
    let append = Entry::Append {
        sequence_number: next,
        record: &octets,
    };
    // A State entry `after` records more, changed.
    let state = |after: u64, change: fn(&mut LogState)| {
        let mut state = counts(&before);
        state.total_record_count += after;
        change(&mut state);
        Entry::State(state)
    };
    // Every kind of change first, so that each has something to take
    // back, then the entry that does not fit.
    let other = encoded(&record(2.0));
    let trailing = [octets.clone(), vec![0]].concat();
    let all_then = |last| {
        let mut resized = counts(&before);
        resized.buffer_size = 1;
        resized.log_enable = false;
        resized.total_record_count = next + 1;
        vec![
            Entry::Replace {
                sequence_number: next - 1,
                record: &other,
            },
            Entry::Purge,
            Entry::Append {
                sequence_number: next,
                record: &other,
            },
            Entry::Append {
                sequence_number: next + 1,
                record: &octets,
            },
            // Room for one: the first of the two goes.
            Entry::State(resized),
            Entry::Settings(&[1, b'n', b'e', b'w']),
            Entry::Receipt {
                completed_at_unix_millis: 90_000,
                key: &[8],
            },
            last,
        ]
    };
    // The record the resize dropped: counted, and no longer held.
    let unheld = Entry::Replace {
        sequence_number: next,
        record: &other,
    };
    let cases: Vec<(&str, Vec<Entry<'_>>)> = vec![
        ("a Replace after everything else", all_then(unheld)),
        (
            "a Replace of a record pushed out",
            vec![Entry::Replace {
                sequence_number: 1,
                record: &octets,
            }],
        ),
        (
            "a receipt the log holds",
            vec![
                append,
                Entry::Receipt {
                    completed_at_unix_millis: 600,
                    key: &[7],
                },
            ],
        ),
        (
            "a record that does not decode",
            vec![
                Entry::Settings(&[0]),
                Entry::Append {
                    sequence_number: next,
                    record: &[0xff, 0xff],
                },
            ],
        ),
        (
            "a record with octets after its end",
            vec![Entry::Append {
                sequence_number: next,
                record: &trailing,
            }],
        ),
        (
            "a Buffer_Size past the cap",
            vec![
                append,
                state(1, |state| state.buffer_size = MAX_AUDIT_RECORDS + 1),
            ],
        ),
        (
            "Stop_When_Full",
            vec![append, state(1, |state| state.stop_when_full = true)],
        ),
        (
            "a notification threshold",
            vec![state(0, |state| state.notification_threshold = 1)],
        ),
        ("a sync marker", vec![append, Entry::Settings(&[])]),
        ("an unknown flag", vec![append, Entry::Settings(&[2])]),
        ("none, with text", vec![append, Entry::Settings(&[0, b'x'])]),
        (
            "text that is not UTF-8",
            vec![append, Entry::Settings(&[1, 0xff, 0xfe])],
        ),
    ];
    for (what, entries) in cases {
        let mut stored = Stored::of(&before);
        stored.transaction(&entries);
        let (read, damaged) = stored.read();
        assert!(damaged, "{what}");
        assert_eq!(level(read, &before), before, "{what}");
    }
    // The first case without its last entry fits, and changes all of it.
    let mut entries = all_then(Entry::Purge);
    entries.pop();
    let mut stored = Stored::of(&before);
    stored.transaction(&entries);
    let (read, damaged) = stored.read();
    assert!(!damaged);
    assert_eq!((read.capacity, read.log_enable), (1, false));
    assert_eq!(read.description.as_deref(), Some("new"));
    assert_eq!(read.records.len(), 1);
    assert_eq!(read.records[0].sequence_number, next + 1);
    assert_eq!(read.completed_receipts.len(), 1);
    assert_eq!(read.total_record_count, next + 1);
    // And each State above is refused for what it names alone: the same
    // entry within an Audit Log's bounds fits.
    let mut stored = Stored::of(&before);
    stored.transaction(&[
        append,
        state(1, |state| state.buffer_size = MAX_AUDIT_RECORDS),
    ]);
    assert!(!stored.read().1);
}
