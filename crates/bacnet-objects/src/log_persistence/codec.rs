//! The octets of one log snapshot slot, and the checks every snapshot passes
//! before it is written or after it is read.
//!
//! A slot is a 26-octet header (magic tag, schema version, object
//! identifier, generation, payload length), the payload, and a CRC-32 of
//! everything before it. The payload holds, in order: Buffer_Size, a flags
//! octet (Enable, Stop_When_Full), Total_Record_Count, Last_Notify_Record,
//! the Records_Since_Notification base, Notification_Threshold, Start_Time
//! and Stop_Time as four
//! octets of date and four of time each, the acquisition settings behind a
//! presence octet, then the references and the records, each list a count
//! followed by length-prefixed Clause 21 encodings. Schema version 2
//! (#1952) ends the payload with the written reporting settings
//! ([`reporting`]); a version 1 slot, which stops after the records, still
//! loads, with none written. Schema version 3 (#2364) adds a written
//! Description after them, in a slot that holds one. Schema version 4
//! (#2921) is the image of a log kept as an image and a journal: version
//! 3's octets, with one presence octet before the Description. It is the
//! only version written; 0.16 and earlier refuse it as an unknown version,
//! so no older build loads an image and passes over the journal beside it.
//! Versions 1 to 3 still load. Every integer is big-endian.
//!
//! A journal's Settings entry ([`encode_settings`]) holds what the payload
//! holds outside its counts and records, as the payload encodes it:
//! Start_Time and Stop_Time, the acquisition settings, the references, and
//! the written reporting settings with the Description.

use crate::prelude::*;
use bacnet_encoding::constructed::{
    decode_device_object_property_reference, decode_event_log_record, decode_log_multiple_record,
    decode_log_record, encode_device_object_property_reference, is_record_too_deep,
};
use bacnet_types::constructed::{
    BACnetDeviceObjectPropertyReference, BACnetEventLogRecord, BACnetLogMultipleRecord,
    BACnetLogRecord,
};
use bacnet_types::enums::{LoggingType, ObjectType, PropertyIdentifier as P};
use bacnet_types::error::{Error, RangeError};
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bytes::BytesMut;

use super::{LogAcquisitionSettings, LogReportingSettings, LogSnapshot};
use crate::durable::crc32;
use crate::log_buffer::ResidentLogRecord;
use crate::log_window::LogWindow;
use crate::snapshot::{PersistenceError, PersistenceErrorKind};
use crate::trend::MAX_LOG_DEVICE_OBJECT_PROPERTIES;

mod reporting;

pub(super) use reporting::MAX_TEXT_OCTETS;

pub(crate) const MAGIC: &[u8; 8] = b"RBLOGS01";
/// The schema written (#2921): the image beside a journal. 0.16 reads up
/// to version 3 and refuses this one.
pub(crate) const SCHEMA_VERSION: u16 = 4;
/// The first schema (#1541), without reporting settings; still read.
pub(crate) const SCHEMA_VERSION_1: u16 = 1;
/// The schema with the written reporting settings (#1952); still read.
pub(crate) const SCHEMA_VERSION_2: u16 = 2;
/// The schema 0.16 wrote for a written Description (#2364); still read.
pub(crate) const SCHEMA_VERSION_DESCRIBED: u16 = 3;
pub(super) const HEADER_LEN: usize = 8 + 2 + 4 + 8 + 4;
pub(super) const TRAILER_LEN: usize = 4;
/// The most octets one record or reference may take in a slot.
const MAX_ELEMENT_BYTES: usize = 1024 * 1024;
/// The most octets a slot may take.
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 256 * 1024 * 1024;
/// What a log snapshot's error text is led by.
pub(crate) const WHAT: &str = "log snapshot";

/// A record family a snapshot can hold: the record of one log object type.
pub(crate) trait SnapshotRecord:
    ResidentLogRecord + PartialEq + Send + Sync + 'static
{
    /// The log object type whose records these are.
    const OBJECT_TYPE: ObjectType;
    /// [`check_buffer_size`]'s refusal, naming [`OBJECT_TYPE`](Self::OBJECT_TYPE):
    /// a static label taking the most records a slot keeps, then the
    /// Buffer_Size refused (#1833).
    const BUFFER_SIZE_REFUSAL: &'static str;
    /// The most octets one record the stack itself makes can take: what a
    /// slot is sized for (see [`check_buffer_size`]).
    const WORST_RECORD_OCTETS: usize;
    /// Decode one record at `offset`, returning it and the offset past it.
    fn decode_at(data: &[u8], offset: usize) -> Result<(Self, usize), Error>;
}

impl SnapshotRecord for BACnetLogRecord {
    const OBJECT_TYPE: ObjectType = ObjectType::TREND_LOG;
    const BUFFER_SIZE_REFUSAL: &'static str =
        "a durable ObjectType::TREND_LOG keeps at most {} records, not Buffer_Size {}";
    /// A timestamp, an any-value at the pollers' 256-octet cap with its
    /// framing, and Status_Flags.
    const WORST_RECORD_OCTETS: usize = 320;
    fn decode_at(data: &[u8], offset: usize) -> Result<(Self, usize), Error> {
        decode_log_record(data, offset)
    }
}

impl SnapshotRecord for BACnetEventLogRecord {
    const OBJECT_TYPE: ObjectType = ObjectType::EVENT_LOG;
    const BUFFER_SIZE_REFUSAL: &'static str =
        "a durable ObjectType::EVENT_LOG keeps at most {} records, not Buffer_Size {}";
    /// A timestamp and a notification no larger than the 1476-octet APDU
    /// it could arrive in.
    const WORST_RECORD_OCTETS: usize = 1_500;
    fn decode_at(data: &[u8], offset: usize) -> Result<(Self, usize), Error> {
        decode_event_log_record(data, offset)
    }
}

impl SnapshotRecord for BACnetLogMultipleRecord {
    const OBJECT_TYPE: ObjectType = ObjectType::TREND_LOG_MULTIPLE;
    const BUFFER_SIZE_REFUSAL: &'static str =
        "a durable ObjectType::TREND_LOG_MULTIPLE keeps at most {} records, not Buffer_Size {}";
    /// A timestamp and one 256-octet any-value, framed, for each of the 64
    /// references a log may hold.
    const WORST_RECORD_OCTETS: usize = 32 + MAX_LOG_DEVICE_OBJECT_PROPERTIES * 264;
    fn decode_at(data: &[u8], offset: usize) -> Result<(Self, usize), Error> {
        decode_log_multiple_record(data, offset)
    }
}

/// Room in a slot for everything but the records: header, trailer, the
/// fixed fields, 64 references, the written reporting settings, whose
/// three message texts [`reporting::MAX_TEXT_OCTETS`] caps, and a written
/// Description under the same cap (about 67 KiB in all, #2364).
const FIXED_ALLOWANCE: usize = 80 * 1024;

/// The largest Buffer_Size an `R` log can keep in a slot: enough of the
/// family's worst-case records, each with its length prefix, to fill the
/// slot cap.
pub(crate) fn max_buffer_size<R: SnapshotRecord>() -> u32 {
    let records = (MAX_SNAPSHOT_BYTES - FIXED_ALLOWANCE) / (R::WORST_RECORD_OCTETS + 4);
    u32::try_from(records).unwrap_or(u32::MAX)
}

/// Refuse a Buffer_Size whose full buffer of worst-case records could
/// outgrow a slot, so a durable log never grows into a state it can't save.
pub(crate) fn check_buffer_size<R: SnapshotRecord>(buffer_size: u32) -> Result<(), Error> {
    let max = max_buffer_size::<R>();
    if buffer_size > max {
        return Err(RangeError::new(R::BUFFER_SIZE_REFUSAL)
            .with_values(u64::from(max), u64::from(buffer_size))
            .into());
    }
    Ok(())
}

fn corrupt(reason: &'static str) -> PersistenceError {
    crate::snapshot::damaged(reason)
}

/// Check what any snapshot of an `R` log must hold, whether it is about to
/// be written or was just read: the identity and generation, the record
/// count against Buffer_Size and Total_Record_Count (as `restore_log_buffer`
/// checks them), the window ends, and the settings and references the
/// object type has.
pub(crate) fn validate<R: SnapshotRecord>(
    snapshot: &LogSnapshot<R>,
) -> Result<(), PersistenceError> {
    validate_holding(snapshot, snapshot.records.len())
}

/// [`validate`] for a snapshot whose records are held elsewhere, `held` of
/// them: a journal's replay keeps them in a ring beside it.
pub(crate) fn validate_holding<R: SnapshotRecord>(
    snapshot: &LogSnapshot<R>,
    held: usize,
) -> Result<(), PersistenceError> {
    if snapshot.object_identifier.object_type() != R::OBJECT_TYPE {
        return Err(PersistenceError::new(
            PersistenceErrorKind::OtherObject,
            "is for an object type that doesn't hold these records",
        ));
    }
    if snapshot.generation == 0 {
        return Err(corrupt("generation must be nonzero"));
    }
    if held > snapshot.buffer_size as usize {
        return Err(corrupt("holds more records than Buffer_Size"));
    }
    if snapshot.total_record_count == 0 && held > 0 {
        return Err(corrupt("holds records with a Total_Record_Count of 0"));
    }
    if snapshot.log_enable
        && snapshot.stop_when_full
        && held > 0
        && held >= snapshot.buffer_size as usize
    {
        return Err(corrupt(
            "holds a full buffer while Stop_When_Full and Enable are both TRUE",
        ));
    }
    let mut window = LogWindow::default();
    window
        .set(P::START_TIME, snapshot.start_time)
        .and_then(|()| window.set(P::STOP_TIME, snapshot.stop_time))
        .map_err(|_| corrupt("holds a Start_Time or Stop_Time no write takes"))?;
    let references = snapshot.log_device_object_property.len();
    let (acquisition_allowed, max_references) = match R::OBJECT_TYPE {
        ObjectType::TREND_LOG => (
            &[
                LoggingType::POLLED,
                LoggingType::TRIGGERED,
                LoggingType::COV,
            ][..],
            1,
        ),
        ObjectType::TREND_LOG_MULTIPLE => (
            &[LoggingType::POLLED, LoggingType::TRIGGERED][..],
            MAX_LOG_DEVICE_OBJECT_PROPERTIES,
        ),
        _ => (&[][..], 0),
    };
    match (&snapshot.acquisition, acquisition_allowed.is_empty()) {
        (None, true) => {}
        (Some(acquisition), false) => {
            if !acquisition_allowed.contains(&acquisition.logging_type) {
                return Err(corrupt("holds a Logging_Type this log can't take"));
            }
            if acquisition.logging_type != LoggingType::POLLED && acquisition.log_interval != 0 {
                return Err(corrupt(
                    "holds a nonzero Log_Interval for a log that isn't POLLED",
                ));
            }
        }
        (None, false) => return Err(corrupt("lacks the acquisition settings of a trend log")),
        (Some(_), true) => return Err(corrupt("holds acquisition settings an Event Log lacks")),
    }
    if references > max_references {
        return Err(corrupt(
            "holds more Log_DeviceObjectProperty references than the log takes",
        ));
    }
    for reference in &snapshot.log_device_object_property {
        crate::device_reference::check_device_member(reference.device_identifier)
            .map_err(|_| corrupt("holds a reference whose device isn't a Device"))?;
    }
    reporting::validate(R::OBJECT_TYPE, &snapshot.reporting)
}

/// The slot octets for `snapshot`, after [`validate`]. Every refusal is
/// [`OutOfRange`](PersistenceErrorKind::RefusedOnEncode): nothing was stored, so
/// nothing is damaged.
pub(crate) fn encode<R: SnapshotRecord>(
    snapshot: &LogSnapshot<R>,
) -> Result<Vec<u8>, PersistenceError> {
    encode_slot(snapshot).map_err(|error| error.in_format(WHAT))
}

fn encode_slot<R: SnapshotRecord>(snapshot: &LogSnapshot<R>) -> Result<Vec<u8>, PersistenceError> {
    validate(snapshot)
        .map_err(|error| error.with_kind(crate::snapshot::PersistenceErrorKind::RefusedOnEncode))?;
    // The header goes first, its payload length filled in at the end, so
    // the payload is written in place rather than copied in after (#2233).
    let mut data = Vec::new();
    data.extend_from_slice(MAGIC);
    data.extend_from_slice(&SCHEMA_VERSION.to_be_bytes());
    data.extend_from_slice(&snapshot.object_identifier.encode());
    data.extend_from_slice(&snapshot.generation.to_be_bytes());
    data.extend_from_slice(&[0; 4]);
    data.extend_from_slice(&snapshot.buffer_size.to_be_bytes());
    data.push(u8::from(snapshot.log_enable) | (u8::from(snapshot.stop_when_full) << 1));
    data.extend_from_slice(&snapshot.total_record_count.to_be_bytes());
    data.extend_from_slice(&snapshot.last_notify_record.to_be_bytes());
    data.extend_from_slice(&snapshot.records_since_notification_from.to_be_bytes());
    data.extend_from_slice(&snapshot.notification_threshold.to_be_bytes());
    let mut element =
        element_buffer(snapshot.log_device_object_property.len() + snapshot.records.len());
    put_settings_head(
        &mut data,
        snapshot.start_time,
        snapshot.stop_time,
        snapshot.acquisition.as_ref(),
        &snapshot.log_device_object_property,
        &mut element,
    )?;
    put_list(&mut data, &snapshot.records, &mut element, |record, buf| {
        record.encode(buf)
    })?;
    reporting::put(&mut data, &snapshot.reporting, &mut element);
    let payload_len = data.len() - HEADER_LEN;
    if data.len() + TRAILER_LEN > MAX_SNAPSHOT_BYTES {
        return Err(crate::snapshot::refused_on_encode(
            "length exceeds the slot cap",
        ));
    }
    data[HEADER_LEN - 4..HEADER_LEN].copy_from_slice(&(payload_len as u32).to_be_bytes());
    let checksum = crc32(&data);
    data.extend_from_slice(&checksum.to_be_bytes());
    Ok(data)
}

/// The settings a payload holds before its records, appended to `data`:
/// the window's ends, the acquisition settings behind a presence octet,
/// and the references.
fn put_settings_head(
    data: &mut Vec<u8>,
    start_time: (Date, Time),
    stop_time: (Date, Time),
    acquisition: Option<&LogAcquisitionSettings>,
    references: &[BACnetDeviceObjectPropertyReference],
    element: &mut BytesMut,
) -> Result<(), PersistenceError> {
    for (date, time) in [start_time, stop_time] {
        data.extend_from_slice(&date.encode());
        data.extend_from_slice(&time.encode());
    }
    match acquisition {
        None => data.push(0),
        Some(acquisition) => {
            data.push(1);
            data.extend_from_slice(&acquisition.logging_type.to_raw().to_be_bytes());
            data.extend_from_slice(&acquisition.log_interval.to_be_bytes());
            data.push(u8::from(acquisition.align_intervals));
            data.extend_from_slice(&acquisition.interval_offset.to_be_bytes());
        }
    }
    put_list(data, references, element, |reference, buf| {
        encode_device_object_property_reference(buf, reference);
        Ok(())
    })
}

/// What a log's image holds outside its counts and records: the payload of
/// a journal's Settings entry.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LogSettings {
    pub(crate) start_time: (Date, Time),
    pub(crate) stop_time: (Date, Time),
    pub(crate) acquisition: Option<LogAcquisitionSettings>,
    pub(crate) log_device_object_property: Vec<BACnetDeviceObjectPropertyReference>,
    pub(crate) reporting: LogReportingSettings,
}

/// The octets of a Settings entry for `settings`: the fields in the
/// image's order and encoding, without the counts and records between
/// them. Never empty, so an entry with no octets can mean something else.
pub(crate) fn encode_settings(settings: &LogSettings) -> Result<Vec<u8>, PersistenceError> {
    let mut data = Vec::new();
    let mut element = element_buffer(settings.log_device_object_property.len());
    put_settings_head(
        &mut data,
        settings.start_time,
        settings.stop_time,
        settings.acquisition.as_ref(),
        &settings.log_device_object_property,
        &mut element,
    )
    .map_err(|error| error.in_format(WHAT))?;
    reporting::put(&mut data, &settings.reporting, &mut element);
    Ok(data)
}

/// Read the octets [`encode_settings`] wrote. The caller checks them as
/// part of the snapshot they go into ([`validate`]).
pub(crate) fn decode_settings(octets: &[u8]) -> Result<LogSettings, PersistenceError> {
    let mut reader = Reader {
        data: octets,
        offset: 0,
    };
    let (start_time, stop_time, acquisition, log_device_object_property) =
        read_settings_head(&mut reader)?;
    let reporting = reporting::read(&mut reader, reporting::Described::Flagged)?;
    if reader.offset != reader.data.len() {
        return Err(corrupt("settings have trailing octets"));
    }
    Ok(LogSettings {
        start_time,
        stop_time,
        acquisition,
        log_device_object_property,
        reporting,
    })
}

type SettingsHead = (
    (Date, Time),
    (Date, Time),
    Option<LogAcquisitionSettings>,
    Vec<BACnetDeviceObjectPropertyReference>,
);

fn read_settings_head(reader: &mut Reader<'_>) -> Result<SettingsHead, PersistenceError> {
    let start_time = reader.date_time("Start_Time")?;
    let stop_time = reader.date_time("Stop_Time")?;
    let acquisition = if reader.flag("acquisition presence")? {
        Some(LogAcquisitionSettings {
            logging_type: LoggingType::from_raw(reader.u32("Logging_Type")?),
            log_interval: reader.u32("Log_Interval")?,
            align_intervals: reader.flag("Align_Intervals")?,
            interval_offset: reader.u32("Interval_Offset")?,
        })
    } else {
        None
    };
    let references = reader.list(
        "Log_DeviceObjectProperty",
        MAX_LOG_DEVICE_OBJECT_PROPERTIES,
        decode_device_object_property_reference,
    )?;
    Ok((start_time, stop_time, acquisition, references))
}

/// A buffer to encode `count` elements in one at a time: room for a
/// typical one from the start, so it isn't grown octet run by octet run
/// for each snapshot, and no allocation at all for none (#2233).
fn element_buffer(count: usize) -> BytesMut {
    BytesMut::with_capacity(if count == 0 { 0 } else { 64 })
}

/// Append `items` to `data`, a slot under construction whose payload starts
/// at [`HEADER_LEN`].
fn put_list<T>(
    data: &mut Vec<u8>,
    items: &[T],
    element: &mut BytesMut,
    encode: impl Fn(&T, &mut BytesMut) -> Result<(), Error>,
) -> Result<(), PersistenceError> {
    let count = u32::try_from(items.len())
        .map_err(|_| crate::snapshot::refused_on_encode("list is too long"))?;
    data.extend_from_slice(&count.to_be_bytes());
    for item in items {
        element.clear();
        encode(item, element).map_err(|_| {
            crate::snapshot::refused_on_encode("holds an element that doesn't encode")
        })?;
        if element.len() > MAX_ELEMENT_BYTES {
            return Err(crate::snapshot::refused_on_encode(
                "element length exceeds the element cap",
            ));
        }
        data.extend_from_slice(&(element.len() as u32).to_be_bytes());
        data.extend_from_slice(element);
        if data.len() - HEADER_LEN > MAX_SNAPSHOT_BYTES {
            return Err(crate::snapshot::refused_on_encode(
                "length exceeds the slot cap",
            ));
        }
    }
    Ok(())
}

/// Read one slot's octets as a snapshot for `expected`.
///
/// A slot that is damaged, or not a snapshot at all, fails with an error
/// that [is damage](PersistenceError::is_damage): the other slot may still
/// serve. A sound slot this log must not take (another object's, or a
/// schema this build can't read) fails with one that isn't, and loading
/// stops there rather than falling back to an older slot.
pub(crate) fn decode<R: SnapshotRecord>(
    data: &[u8],
    expected: ObjectIdentifier,
) -> Result<LogSnapshot<R>, PersistenceError> {
    decode_slot(data, expected).map_err(|error| error.in_format(WHAT))
}

fn decode_slot<R: SnapshotRecord>(
    data: &[u8],
    expected: ObjectIdentifier,
) -> Result<LogSnapshot<R>, PersistenceError> {
    verify_integrity(data)?;
    let version = u16::from_be_bytes([data[8], data[9]]);
    if !(SCHEMA_VERSION_1..=SCHEMA_VERSION).contains(&version) {
        return Err(PersistenceError::new(
            PersistenceErrorKind::UnknownVersion(version),
            "",
        ));
    }
    match ObjectIdentifier::decode(&data[10..14]) {
        Ok(oid) if oid == expected => {}
        Ok(_) => {
            return Err(PersistenceError::new(
                PersistenceErrorKind::OtherObject,
                "belongs to another object",
            ));
        }
        Err(_) => return Err(corrupt("holds an object identifier that doesn't decode")),
    }
    decode_payload(data, version, expected)
}

fn verify_integrity(data: &[u8]) -> Result<(), PersistenceError> {
    if data.len() > MAX_SNAPSHOT_BYTES {
        return Err(PersistenceError::new(
            PersistenceErrorKind::TooLarge,
            "is longer than a slot may be",
        ));
    }
    if data.len() < HEADER_LEN + TRAILER_LEN {
        return Err(crate::snapshot::truncated("is truncated"));
    }
    if &data[..8] != MAGIC {
        return Err(PersistenceError::new(
            PersistenceErrorKind::NotThisFormat,
            "magic is invalid",
        ));
    }
    // In 64 bits: an erased length field (all ones) would overflow a 32-bit
    // usize.
    let payload_len = u64::from(u32::from_be_bytes(data[22..26].try_into().unwrap()));
    let declared = (HEADER_LEN + TRAILER_LEN) as u64 + payload_len;
    if declared > data.len() as u64 {
        return Err(crate::snapshot::truncated(
            "declared length does not match its length",
        ));
    }
    if declared != data.len() as u64 {
        return Err(corrupt("declared length does not match its length"));
    }
    let checksum_at = data.len() - TRAILER_LEN;
    let stored = u32::from_be_bytes(data[checksum_at..].try_into().unwrap());
    if crc32(&data[..checksum_at]) != stored {
        return Err(corrupt("checksum is invalid"));
    }
    Ok(())
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize, field: &'static str) -> Result<&'a [u8], PersistenceError> {
        let end = self
            .offset
            .checked_add(length)
            .filter(|&end| end <= self.data.len())
            .ok_or(crate::snapshot::truncated("is truncated").in_field(field))?;
        let value = &self.data[self.offset..end];
        self.offset = end;
        Ok(value)
    }

    fn u8(&mut self, field: &'static str) -> Result<u8, PersistenceError> {
        Ok(self.take(1, field)?[0])
    }

    fn u32(&mut self, field: &'static str) -> Result<u32, PersistenceError> {
        Ok(u32::from_be_bytes(self.take(4, field)?.try_into().unwrap()))
    }

    fn flag(&mut self, field: &'static str) -> Result<bool, PersistenceError> {
        match self.u8(field)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(corrupt("is not a Boolean").in_field(field)),
        }
    }

    fn date_time(&mut self, field: &'static str) -> Result<(Date, Time), PersistenceError> {
        let undecodable = || corrupt("does not decode").in_field(field);
        let date = Date::decode(self.take(4, field)?).map_err(|_| undecodable())?;
        let time = Time::decode(self.take(4, field)?).map_err(|_| undecodable())?;
        Ok((date, time))
    }

    /// A count of at most `cap`, then that many length-prefixed elements,
    /// each decoded whole by `decode`. The count is checked against `cap`
    /// and what the payload can hold before anything is reserved for it, so
    /// a crafted count can't reserve more than a valid snapshot needs.
    fn list<T>(
        &mut self,
        field: &'static str,
        cap: usize,
        decode: impl Fn(&[u8], usize) -> Result<(T, usize), Error>,
    ) -> Result<Vec<T>, PersistenceError> {
        let count = self.u32(field)? as usize;
        if count > cap || count > (self.data.len() - self.offset) / 4 {
            return Err(corrupt("count is too large").in_field(field));
        }
        // Reserve a modest start, and never more than the octets left could
        // fill; a long list grows as its elements decode.
        let room = (self.data.len() - self.offset) / core::mem::size_of::<T>().max(1);
        let mut items = Vec::with_capacity(count.min(4096).min(room));
        for _ in 0..count {
            let length = self.u32(field)? as usize;
            if length > MAX_ELEMENT_BYTES {
                return Err(corrupt("element is too long").in_field(field));
            }
            let element = self.take(length, field)?;
            let (item, end) = decode(element, 0)
                .map_err(|_| corrupt("element does not decode").in_field(field))?;
            if end != element.len() {
                return Err(corrupt("element has trailing octets").in_field(field));
            }
            items.push(item);
        }
        Ok(items)
    }
}

fn decode_payload<R: SnapshotRecord>(
    data: &[u8],
    version: u16,
    object_identifier: ObjectIdentifier,
) -> Result<LogSnapshot<R>, PersistenceError> {
    let generation = u64::from_be_bytes(data[14..22].try_into().unwrap());
    let mut reader = Reader {
        data: &data[HEADER_LEN..data.len() - TRAILER_LEN],
        offset: 0,
    };
    let buffer_size = reader.u32("Buffer_Size")?;
    let flags = reader.u8("flags")?;
    if flags & !0b11 != 0 {
        return Err(corrupt("flags hold unknown bits"));
    }
    let total_record_count = reader.u32("Total_Record_Count")?;
    let last_notify_record = reader.u32("Last_Notify_Record")?;
    let records_since_notification_from = reader.u32("Records_Since_Notification base")?;
    let notification_threshold = reader.u32("Notification_Threshold")?;
    let (start_time, stop_time, acquisition, log_device_object_property) =
        read_settings_head(&mut reader)?;
    let records = reader.list(
        "record",
        buffer_size.min(max_buffer_size::<R>()) as usize,
        R::decode_at,
    )?;
    let reporting = match version {
        SCHEMA_VERSION_1 => LogReportingSettings::default(),
        SCHEMA_VERSION_2 => reporting::read(&mut reader, reporting::Described::Never)?,
        SCHEMA_VERSION_DESCRIBED => reporting::read(&mut reader, reporting::Described::Always)?,
        _ => reporting::read(&mut reader, reporting::Described::Flagged)?,
    };
    if reader.offset != reader.data.len() {
        return Err(corrupt("payload has trailing octets"));
    }
    let mut snapshot = LogSnapshot {
        object_identifier,
        generation,
        buffer_size,
        log_enable: flags & 1 != 0,
        stop_when_full: flags & 2 != 0,
        total_record_count,
        records,
        last_notify_record,
        records_since_notification_from,
        notification_threshold,
        start_time,
        stop_time,
        acquisition,
        log_device_object_property,
        reporting,
    };
    validate(&snapshot)?;
    // A record that decodes but would not encode again could never be
    // served, so such a slot is as damaged as one that fails to decode. The
    // exception is a record an older build saved nested deeper than a
    // ReadRange-ACK carries (#2474): every field of it is sound, so it is
    // dropped and the rest restores, the records older than it each taking
    // the number one higher.
    let mut scratch = element_buffer(snapshot.records.len());
    let mut too_deep = Vec::new();
    for (index, record) in snapshot.records.iter().enumerate() {
        scratch.clear();
        match record.encode(&mut scratch) {
            Ok(()) => {}
            Err(error) if is_record_too_deep(&error) => too_deep.push(index),
            Err(_) => return Err(corrupt("holds a record that doesn't encode")),
        }
    }
    if !too_deep.is_empty() {
        log_warn!(
            log = %object_identifier,
            dropped = too_deep.len(),
            "Dropping saved log records nested too deep for a ReadRange-ACK to carry"
        );
        let mut index = 0;
        snapshot.records.retain(|_| {
            index += 1;
            !too_deep.contains(&(index - 1))
        });
    }
    Ok(snapshot)
}
