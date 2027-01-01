//! Durable storage for the Trend Log, Trend Log Multiple and Event Log
//! (#1541, #2921).
//!
//! A log built with `with_storage` (for example
//! [`TrendLogObject::with_storage`]) keeps itself in a [`LogStorage`]: two
//! image slots and a journal. The *image* is the whole log at one moment
//! ([`crate::snapshot::log`]); the *journal* is every change since, each a
//! small transaction ([`crate::snapshot::journal`]). A record costs its
//! own octets and a few dozen more, whatever the log's size, where 0.16
//! wrote the whole log again at each commit.
//!
//! # What is durable when
//!
//! A change is appended to the journal as it is made, and the journal is
//! *synchronized*, which is what makes it survive a power loss, on a
//! cadence ([`LogCommitCadence`]):
//!
//! - once [`records`](LogCommitCadence::records) records have been
//!   journaled since the last sync, as a record lands;
//! - once [`interval`](LogCommitCadence::interval) has passed since the
//!   server's once-a-second pass first saw a change no sync had covered;
//! - once more when the server stops, and when the log is dropped.
//!
//! The defaults, 100 records or 60 seconds, bound what a power loss costs
//! to about one interval of records. A log that only an application
//! drives, with no server, synchronizes by count and when dropped. A
//! power loss keeps a prefix of the changes since the last sync, never
//! part of one, and leaves no report behind: the start cuts off what was
//! never whole and carries on.
//!
//! The log's side works under the database guard and only compares the
//! log with what it handed over last and queues the difference; every
//! storage call runs on the log's own writer thread ([`crate::durable`]),
//! so no file I/O happens under the guard, with two exceptions that wait
//! for the writer where they stand: a write of a reporting setting that
//! nobody staged, and a record that finds the journal at its hard cap.
//!
//! # Checkpoints and bounds
//!
//! When the journal reaches the size of the last image, and never under
//! 64 KiB, the writer folds it into a new image in the slot that does not
//! hold the newest one, then empties the journal: a *checkpoint*. It reads
//! the image and the journal back from storage and writes nothing unless
//! they come to exactly what it has written. A checkpoint gives way to a
//! caller waiting under the guard and to a busy log; at twice that size,
//! the journal's hard cap, it runs through and the record that found it
//! there waits. So a log's files hold at most two images and a journal of
//! twice an image, or 128 KiB.
//!
//! The writer's queue holds at most 256 transactions or 1 MiB. A log that
//! outruns its disk past that has the queue replaced by one image written
//! from memory.
//!
//! # Failing storage
//!
//! After any storage call fails, nothing more is appended: what the files
//! hold is in doubt. The log goes on taking records in memory and writes
//! itself whole from memory, as an image under a new number, at once and
//! then on a backoff from one second to a minute, counted by the server's
//! pass, and once more at a stop or drop. Appends resume when an image has
//! landed and the journal is empty behind it.
//!
//! # Reopening
//!
//! A start loads the newer image that verifies, applies the journal's
//! transactions that follow on from it, and gives the log back its
//! Enable, Stop_When_Full, records and Total_Record_Count, its
//! BUFFER_READY counting (Last_Notify_Record and where
//! Records_Since_Notification counts from) with Notification_Threshold,
//! and the settings a peer can write: Start_Time and Stop_Time, and on
//! the trend logs Logging_Type, Log_Interval, Align_Intervals,
//! Interval_Offset and Log_DeviceObjectProperty. Buffer_Size is the
//! application's (peers can't write it), so the one the constructor is
//! given wins over the saved one: a larger size keeps every record, and a
//! smaller one keeps the newest records that fit and logs a warning
//! naming both sizes. A Buffer_Size whose full buffer of the family's
//! worst-case records couldn't fit a slot's 256 MiB is refused.
//! The settings above that the application applies after opening replace
//! the stored ones, so an application that configures its logs on every
//! start should skip that for a log that
//! [reopened](crate::trend::TrendLogObject::reopened). The written
//! reporting settings work the other way round (see below).
//!
//! A reopened log then appends one LOG_INTERRUPTED status record, which
//! tells readers samples may be missing across the restart (Clauses
//! 12.25.14, 12.27.13 and 12.30.19). It is stamped with the device clock the
//! first time the log can read a valid one: as it joins an `ObjectDatabase`
//! with a clock, or at the next record or window look after that. A record
//! that arrives while no valid clock is bound lends the interruption its own
//! timestamp, so the record still lands after it. Calling
//! `record_interruption` first stands in for it. A log that reopens full
//! and stopped (Enable FALSE, as Stop_When_Full leaves it) skips the marker
//! rather than push out its oldest record; a stopped log with room takes it,
//! marked LOG_DISABLED too.
//!
//! # Damage
//!
//! A journal that fails a checksum in octets a sync had covered, or whose
//! transactions do not follow on, is damaged. The log starts from what
//! verified before the damage. Total_Record_Count moves past every record
//! number the journal shows was given out, so no number is given to a
//! second record; the records kept are numbered back from the new count.
//! Before anything is rewritten the journal is copied to
//! `<path>.journal.damaged.<n>` (the first copy ever made and the seven
//! most recent stay), and a warning says so. The state is then written as
//! an image and the journal emptied.
//!
//! # Upgrading from 0.16
//!
//! The first open by this build reads a 0.16 log's slots in place and
//! writes the log again as an image of schema version 4, which 0.16
//! refuses to load: there is no way back to the older build short of
//! restoring the files it wrote. The journal and the lock file belong to
//! the log from then on; back the slots and the journal up together, with
//! the server stopped.
//!
//! # Written reporting settings (#1952)
//!
//! Storage also keeps the reporting settings a write set
//! ([`LogReportingSettings`]): Notification_Class, Event_Enable,
//! Notify_Type, Event_Detection_Enable, Event_Message_Texts_Config and the
//! Event_Algorithm_Inhibit pair on every log, plus Client_COV_Increment and
//! COV_Resubscription_Interval on a Trend Log (Table 12-35 gives a Trend Log
//! Multiple neither). Only a written setting is kept; the application's
//! setter governs one no write has set. Once a write has set one, the saved
//! value wins over its setter on every later start, so an application that
//! configures its logs at each start keeps a peer's write.
//! `clear_written_reporting` (on each log) drops them all, so the setters
//! apply again.
//!
//! A written Description is kept the same way, beside these settings
//! (#2364): saved before it is answered, winning over `set_description`
//! until `clear_written_reporting`, and dropped by it. A NULL changes
//! nothing and is never saved, and a Description past 16 KiB is refused
//! with RESOURCES / NO_SPACE_TO_WRITE_PROPERTY. Clause 12 says nothing
//! about restarts, so keeping it is this stack's choice: a head end that
//! labelled a log expects the label to stay.
//!
//! These writes don't wait for the cadence. A write of one of them is
//! journaled and the journal synchronized before the log serves it, and it
//! is refused with DEVICE / OPERATIONAL_PROBLEM, the old value kept, when
//! that fails. The bundled server stages it, so the sync runs with the
//! database guard dropped ([`crate::durable`]); while a write is staged
//! nothing else is handed to the writer, so nothing can put the old value
//! back in storage after the request is answered. A write nobody staged is
//! journaled where it is and waits for the sync.
//!
//! # Deleting a log
//!
//! Storage outlives the object: a log removed from the database leaves its
//! files, and one built again on the same storage reopens from them.
//! Delete the slots and the journal, together, to start afresh.
//!
//! [`TrendLogObject::with_storage`]: crate::trend::TrendLogObject::with_storage

use crate::prelude::*;
use core::time::Duration;

use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::constructed::{
    BACnetDeviceObjectPropertyReference, BACnetObjectPropertyReference,
};
use bacnet_types::enums::{LoggingType, NotifyType};
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};

// The snapshot format, public as `crate::snapshot::log`.
pub(crate) mod codec;
pub mod storage;
pub(crate) mod store;

#[cfg(feature = "std")]
pub use storage::{FileLogPaths, FileLogStorage};
pub use storage::{
    LockPolicy, LogLengths, LogLimits, LogOpened, LogPart, LogStorage, MAX_DAMAGED_COPIES,
    MAX_PART_LEN, MemoryLogFiles, MemoryLogStorage, WriterExclusion,
};

/// The settings that say how a Trend Log or Trend Log Multiple acquires its
/// records, as storage keeps them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogAcquisitionSettings {
    /// Logging_Type: POLLED, TRIGGERED, or on a Trend Log COV.
    pub logging_type: LoggingType,
    /// Log_Interval in hundredths of a second; zero while TRIGGERED or COV.
    pub log_interval: u32,
    /// Align_Intervals.
    pub align_intervals: bool,
    /// Interval_Offset in hundredths of a second.
    pub interval_offset: u32,
}

/// The reporting settings a write set on a log, as its snapshot keeps them
/// (#1952). Each is `None` until a write sets it; see the
/// [module documentation](self).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LogReportingSettings {
    /// Notification_Class.
    pub notification_class: Option<u32>,
    /// Event_Enable.
    pub event_enable: Option<EventTransitionBits>,
    /// Notify_Type.
    pub notify_type: Option<NotifyType>,
    /// Event_Detection_Enable.
    pub event_detection_enable: Option<bool>,
    /// Event_Message_Texts_Config, ordered TO_OFFNORMAL, TO_FAULT,
    /// TO_NORMAL; at most 16 KiB of UTF-8 each, as a durable log refuses a
    /// longer write.
    pub event_message_texts_config: Option<[String; 3]>,
    /// Event_Algorithm_Inhibit_Ref, when a write set one. A write of the
    /// unset form leaves `None`, which reopens as unset too.
    pub event_algorithm_inhibit_ref: Option<BACnetObjectPropertyReference>,
    /// Event_Algorithm_Inhibit.
    pub event_algorithm_inhibit: Option<bool>,
    /// Client_COV_Increment, on a Trend Log only: `Some(None)` for a
    /// written NULL, as `set_client_cov_increment` takes it.
    pub client_cov_increment: Option<Option<f32>>,
    /// COV_Resubscription_Interval in seconds, on a Trend Log only.
    pub cov_resubscription_interval: Option<u32>,
    /// Description, which a log keeps beside these settings (#2364); at
    /// most 16 KiB of UTF-8, as a durable log refuses a longer write.
    pub description: Option<String>,
}

/// The durable state of one Trend Log (`R` = `BACnetLogRecord`), Trend Log
/// Multiple (`BACnetLogMultipleRecord`) or Event Log (`BACnetEventLogRecord`).
#[derive(Debug, Clone, PartialEq)]
pub struct LogSnapshot<R> {
    /// The log this state belongs to.
    pub object_identifier: ObjectIdentifier,
    /// Nonzero: the number of the last journal transaction the image
    /// holds, or the number an image written from memory was given. The
    /// slot of the higher generation is the newer.
    pub generation: u64,
    /// Buffer_Size.
    pub buffer_size: u32,
    /// Enable.
    pub log_enable: bool,
    /// Stop_When_Full.
    pub stop_when_full: bool,
    /// Total_Record_Count; the newest record carries this number.
    pub total_record_count: u32,
    /// The resident records, oldest first.
    pub records: Vec<R>,
    /// Last_Notify_Record.
    pub last_notify_record: u32,
    /// The Total_Record_Count Records_Since_Notification counts from: the
    /// count at the last report, purge or start of detection.
    pub records_since_notification_from: u32,
    /// Notification_Threshold: the records that make a BUFFER_READY report,
    /// zero for none.
    pub notification_threshold: u32,
    /// Start_Time, as a local date and time; every field unspecified for an
    /// open start.
    pub start_time: (Date, Time),
    /// Stop_Time, under the same rules as `start_time`.
    pub stop_time: (Date, Time),
    /// The acquisition settings of a Trend Log or Trend Log Multiple; `None`
    /// for an Event Log, which has none.
    pub acquisition: Option<LogAcquisitionSettings>,
    /// Log_DeviceObjectProperty: at most one reference on a Trend Log, up to
    /// [`MAX_LOG_DEVICE_OBJECT_PROPERTIES`](crate::trend::MAX_LOG_DEVICE_OBJECT_PROPERTIES)
    /// on a Trend Log Multiple, none on an Event Log.
    pub log_device_object_property: Vec<BACnetDeviceObjectPropertyReference>,
    /// The reporting settings a write set (#1952); none in a snapshot of
    /// the first schema version, which still loads.
    pub reporting: LogReportingSettings,
}

/// When a durable log synchronizes its journal: after `records` new
/// records or `interval` of time with a change no sync has covered,
/// whichever comes first, and once more as the server stops or the log is
/// dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogCommitCadence {
    /// Synchronize once this many records have been journaled since the
    /// last sync. Zero turns the count trigger off.
    pub records: u32,
    /// Synchronize once this long has passed since the server's pass first
    /// saw a change no sync had covered. The server looks once a second,
    /// so it is met to within about a second. Zero turns the time trigger
    /// off.
    pub interval: Duration,
}

impl LogCommitCadence {
    /// The default count trigger: 100 records.
    pub const DEFAULT_RECORDS: u32 = 100;
    /// The default time trigger: 60 seconds.
    pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(60);
}

impl Default for LogCommitCadence {
    /// 100 records or 60 seconds.
    fn default() -> Self {
        Self {
            records: Self::DEFAULT_RECORDS,
            interval: Self::DEFAULT_INTERVAL,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;

// std: these reopen logs through the file backend.
#[cfg(all(test, feature = "std"))]
mod reopen_tests;

#[cfg(test)]
mod cadence_tests;

#[cfg(test)]
mod journal_tests;

// std: it reads and writes fixture files, and uses the file-gated helpers.
#[cfg(all(test, feature = "std"))]
mod golden_tests;

#[cfg(test)]
mod release_tests;

#[cfg(test)]
mod start_tests;

#[cfg(test)]
mod store_tests;

// std: these reopen logs through the file backend.
#[cfg(all(test, feature = "std"))]
mod reopen_fit_tests;

#[cfg(test)]
pub(crate) mod codec_tests;

#[cfg(test)]
mod reporting_codec_tests;

#[cfg(test)]
mod description_codec_tests;

#[cfg(test)]
mod reporting_tests;
