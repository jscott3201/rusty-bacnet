use super::*;
use bacnet_objects::file::FileWriteStart;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::enums::FileAccessMethod as ObjectFileAccessMethod;
use bacnet_types::error::RemoteError;

/// Refuse a request whose access method does not match the File object's
/// declared File_Access_Method, or whose declared method cannot be read
/// back as the Clause 21 `BACnetFileAccessMethod` production.
///
/// Clauses 14.1 and 14.2 require SERVICES / INVALID_FILE_ACCESS_METHOD for
/// an access-method mismatch, and Clause 18 defines the code for exactly
/// that case: a read or write request naming the stream or record method
/// when the File object declares the other one. Reading fails
/// closed: a missing, undecodable, or out-of-production property value is
/// treated as a mismatch rather than defaulting to stream or record access.
fn invalid_file_access_method() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::INVALID_FILE_ACCESS_METHOD)
}

/// Refuse a request whose 'File Identifier' names a non-File object type.
///
/// The Clause 14.1.4.1 and 14.2.4.1 error tables assign SERVICES /
/// INCONSISTENT_OBJECT_TYPE to identifiers of non-File objects, and
/// Clause 18 gives an AtomicReadFile request for a non-File object as the
/// code's example. The type is a property of the parameter alone, so it is
/// classified before the object lookup; the standard does not sequence this
/// check against the missing-File-object check, so an absent non-File
/// identifier gets this error rather than OBJECT / UNKNOWN_OBJECT.
fn inconsistent_object_type() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::INCONSISTENT_OBJECT_TYPE)
}

fn validate_file_access_method(
    object: &dyn BACnetObject,
    expected: ObjectFileAccessMethod,
) -> Result<(), Error> {
    let actual = match object.read_property(PropertyIdentifier::FILE_ACCESS_METHOD, None) {
        Ok(PropertyValue::Enumerated(raw)) => raw,
        _ => return Err(invalid_file_access_method()),
    };
    if actual != expected.to_raw() {
        return Err(invalid_file_access_method());
    }
    Ok(())
}

/// Refuse a request whose start position or record is not valid for the
/// file.
///
/// The Clause 14.1 Service Procedure returns an error when 'File Start
/// Position' or 'File Start Record' is negative or beyond the file's end;
/// Clause 18 pairs both parameters with
/// INVALID_FILE_START_POSITION. Clause 14.2 defines only -1 as a negative
/// write start (append), so any other negative value gets the same error.
fn invalid_file_start_position() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::INVALID_FILE_START_POSITION)
}

/// Refuse access to a File object the handler cannot safely use.
///
/// Clause 18 uses FILE_ACCESS_DENIED for locked or inaccessible files,
/// and Clause 14.2.4.1 also uses it for attempted writes to read-only files.
/// Both handlers report a File-typed object whose
/// `file_storage` hook returns `None` this way rather than reading
/// it as empty, and the write handler also reports a `Read_Only` that is
/// TRUE, unreadable, or not a BOOLEAN: like the access-method gate, it
/// fails closed instead of assuming the file is writable.
fn file_access_denied() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED)
}

fn unknown_object() -> Error {
    Error::protocol(ErrorClass::OBJECT, ErrorCode::UNKNOWN_OBJECT)
}

/// Resolved write positions travel in the ACK as an INTEGER; the
/// `FileStorage` contract keeps them within that range, so a value that
/// does not fit is an implementation fault, not a client error.
fn ack_position(actual: u64) -> Result<i32, Error> {
    i32::try_from(actual).map_err(|_| {
        Error::Remote(RemoteError::Error {
            class: ErrorClass::DEVICE,
            code: ErrorCode::INTERNAL_ERROR,
        })
    })
}

/// Handle an AtomicReadFile request.
///
/// The dispatcher holds the object database's read guard for the whole
/// handler, so no AtomicWriteFile can interleave the read (Clause 14
/// atomicity); concurrent AtomicReadFile handlers are admitted and see the
/// same unmodified contents.
#[cfg(test)]
pub(crate) fn handle_atomic_read_file(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
) -> Result<(), Error> {
    read_file(db, service_data, buf, None, |_, _| {}).map_err(|failure| match failure {
        AtomicReadFileFailure::Service(error) => error,
        AtomicReadFileFailure::Budget(_) => unreachable!("unconfigured read has no budget"),
    })
}

/// Keep local budget refusals distinct from pre-existing service/storage errors.
#[derive(Debug)]
pub(crate) enum AtomicReadFileFailure {
    Service(Error),
    Budget(bacnet_types::enums::AbortReason),
}

impl From<Error> for AtomicReadFileFailure {
    fn from(error: Error) -> Self {
        Self::Service(error)
    }
}

/// Apply local request-count and complete service-ACK budgets, keeping the
/// unbudgeted read's validation and storage-error precedence for admitted
/// reads.
#[cfg(any(test, feature = "test-support"))]
pub(crate) fn handle_atomic_read_file_budgeted(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::AtomicReadFileBudget,
) -> Result<(), AtomicReadFileFailure> {
    handle_atomic_read_file_observed(db, service_data, buf, budget, |_, _| {})
}

/// Observe one decoded file outcome without rereading storage. Configured
/// budget failures are not service outcomes; no provisional intent escapes them.
pub(crate) fn handle_atomic_read_file_observed(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::AtomicReadFileBudget,
    completed: impl FnOnce(ObjectIdentifier, &Result<(), Error>),
) -> Result<(), AtomicReadFileFailure> {
    read_file(db, service_data, buf, Some(budget), completed)
}

fn read_file(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: Option<crate::server::AtomicReadFileBudget>,
    completed: impl FnOnce(ObjectIdentifier, &Result<(), Error>),
) -> Result<(), AtomicReadFileFailure> {
    let request = bacnet_services::file::AtomicReadFileRequest::decode(service_data)
        .map_err(Error::into_request_reject)?;
    let target = request.file_identifier;
    let result = match execute_read_file(db, request, buf, budget) {
        Ok(()) => Ok(()),
        Err(AtomicReadFileFailure::Service(error)) => Err(error),
        Err(failure @ AtomicReadFileFailure::Budget(_)) => return Err(failure),
    };
    completed(target, &result);
    result.map_err(AtomicReadFileFailure::Service)
}

fn execute_read_file(
    db: &ObjectDatabase,
    request: bacnet_services::file::AtomicReadFileRequest,
    buf: &mut BytesMut,
    budget: Option<crate::server::AtomicReadFileBudget>,
) -> Result<(), AtomicReadFileFailure> {
    use bacnet_services::common::MAX_DECODED_ITEMS;
    use bacnet_services::file::{AtomicReadFileAck, FileAccessMethod, FileReadAckMethod};

    if request.file_identifier.object_type() != ObjectType::FILE {
        return Err(inconsistent_object_type().into());
    }

    let object = db
        .get(&request.file_identifier)
        .ok_or_else(unknown_object)?;

    // Clause 14.1 Service Procedure, first step: reject an inaccessible
    // File object before its properties are
    // consulted; an object without storage is that case.
    if object.file_storage().is_none() {
        return Err(file_access_denied().into());
    }

    // Clause 14.1: refuse a mismatched access method before any file read
    // or ACK encoding. The request CHOICE maps semantically — Stream means
    // STREAM_ACCESS, Record means RECORD_ACCESS — never by CHOICE tag
    // number (stream is CHOICE [0] but enumeration value 1).
    let expected = match &request.access {
        FileAccessMethod::Stream { .. } => ObjectFileAccessMethod::STREAM_ACCESS,
        FileAccessMethod::Record { .. } => ObjectFileAccessMethod::RECORD_ACCESS,
    };
    validate_file_access_method(object, expected)?;

    let storage = object.file_storage().ok_or_else(file_access_denied)?;

    match request.access {
        FileAccessMethod::Stream {
            file_start_position,
            requested_octet_count,
        } => {
            let start =
                u64::try_from(file_start_position).map_err(|_| invalid_file_start_position())?;
            if budget.is_some_and(|b| {
                u64::from(requested_octet_count) > b.max_requested_stream_octets as u64
            }) {
                return Err(AtomicReadFileFailure::Budget(
                    bacnet_types::enums::AbortReason::OUT_OF_RESOURCES,
                ));
            }
            let read = storage.read_stream(start, u64::from(requested_octet_count))?;
            let ack = AtomicReadFileAck {
                end_of_file: read.end_of_file,
                access: FileReadAckMethod::Stream {
                    file_start_position,
                    file_data: read.data,
                },
            };
            encode_read_ack(&ack, buf, budget)?;
            Ok(())
        }
        FileAccessMethod::Record {
            file_start_record,
            requested_record_count,
        } => {
            let start =
                u64::try_from(file_start_record).map_err(|_| invalid_file_start_position())?;
            if budget
                .is_some_and(|b| u64::from(requested_record_count) > b.max_requested_records as u64)
            {
                return Err(AtomicReadFileFailure::Budget(
                    bacnet_types::enums::AbortReason::OUT_OF_RESOURCES,
                ));
            }
            // The workspace's AtomicReadFile-ACK decoder accepts at most
            // MAX_DECODED_ITEMS records in one SEQUENCE OF, so one ACK never
            // carries more. A client sees 'Returned Record Count' below its
            // request and, while records remain, End Of File FALSE, so it
            // continues from start + returned. Clause 14.1's Service
            // Procedure short-reads only when fewer records remain; this
            // window is a second, local reason.
            let count = u64::from(requested_record_count).min(MAX_DECODED_ITEMS as u64);
            let read = storage.read_records(start, count)?;
            let ack = AtomicReadFileAck {
                end_of_file: read.end_of_file,
                access: FileReadAckMethod::Record {
                    file_start_record,
                    returned_record_count: read.records.len() as u32,
                    file_record_data: read.records,
                },
            };
            encode_read_ack(&ack, buf, budget)?;
            Ok(())
        }
    }
}

fn encode_read_ack(
    ack: &bacnet_services::file::AtomicReadFileAck,
    buf: &mut BytesMut,
    budget: Option<crate::server::AtomicReadFileBudget>,
) -> Result<(), AtomicReadFileFailure> {
    if budget.is_some_and(|b| ack.encoded_len_bounded(b.max_service_ack_bytes).is_none()) {
        return Err(AtomicReadFileFailure::Budget(
            bacnet_types::enums::AbortReason::BUFFER_OVERFLOW,
        ));
    }
    // All budget failures precede encoding: no payload copy or caller mutation
    // is needed to size the owned storage result.
    ack.encode(buf);
    Ok(())
}

/// Handle an AtomicWriteFile request.
///
/// The dispatcher holds the object database's write guard for the whole
/// handler, so the gates, the write, and the ACK are one atomic operation
/// per Clause 14. Pre-write refusals do not invoke a storage write or modify
/// caller output (metadata/hook side effects are excluded); a storage that breaks the
/// [`FileStorage`](bacnet_objects::file::FileStorage) position contract
/// can leave the object mutated and still draw DEVICE / INTERNAL_ERROR
/// from the ACK conversion.
#[cfg(test)]
pub(crate) fn handle_atomic_write_file(
    db: &mut ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
) -> Result<(), Error> {
    write_file(db, service_data, buf, None, &mut Unobserved).map_err(|failure| match failure {
        AtomicWriteFileFailure::Service(error) => error,
        AtomicWriteFileFailure::Budget => unreachable!("unconfigured write has no budget"),
    })
}

/// A local admission refusal is not an opaque storage `Error::abort`.
#[derive(Debug)]
pub(crate) enum AtomicWriteFileFailure {
    Service(Error),
    Budget,
}

impl From<Error> for AtomicWriteFileFailure {
    fn from(error: Error) -> Self {
        Self::Service(error)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn handle_atomic_write_file_budgeted(
    db: &mut ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::AtomicWriteFileBudget,
) -> Result<(), AtomicWriteFileFailure> {
    handle_atomic_write_file_observed(db, service_data, buf, budget, &mut Unobserved)
}

/// What watches an AtomicWriteFile under the caller's database guard.
pub(crate) trait AtomicWriteObserver {
    /// Whether the stream writes to `file` are the observer's to make
    /// ([`commit_stream`](Self::commit_stream)). Such a File lends no
    /// storage of its own to write, which is otherwise refused.
    fn writes(&self, db: &ObjectDatabase, file: &ObjectIdentifier) -> bool;

    /// Make the stream write to `file` in the File's place, when it is
    /// one only the observer may make (a certificate File of a BACnet/SC
    /// port, #2852): the position written at, or the refusal. `None` for
    /// any other File, which its own storage takes. Called once the
    /// request has passed every check ahead of the storage.
    fn commit_stream(
        &mut self,
        db: &mut ObjectDatabase,
        file: ObjectIdentifier,
        start: FileWriteStart,
        data: &[u8],
    ) -> Option<Result<u64, Error>>;

    /// The outcome of a request the service decoder accepted.
    fn completed(
        &mut self,
        db: &mut ObjectDatabase,
        target: ObjectIdentifier,
        result: &Result<(), Error>,
    );
}

/// No observer: every write is the File's own storage's.
#[cfg(any(test, feature = "test-support"))]
pub(crate) struct Unobserved;

#[cfg(any(test, feature = "test-support"))]
impl AtomicWriteObserver for Unobserved {
    fn writes(&self, _: &ObjectDatabase, _: &ObjectIdentifier) -> bool {
        false
    }

    fn commit_stream(
        &mut self,
        _: &mut ObjectDatabase,
        _: ObjectIdentifier,
        _: FileWriteStart,
        _: &[u8],
    ) -> Option<Result<u64, Error>> {
        None
    }

    fn completed(&mut self, _: &mut ObjectDatabase, _: ObjectIdentifier, _: &Result<(), Error>) {}
}

/// Observe non-budget outcomes accepted by the service decoder, under the
/// caller's database guard. The decoder refuses a request with octets after
/// its last member, so such a request writes nothing and never reaches the
/// hook, like any other decoder rejection or configured pre-execution overload.
pub(crate) fn handle_atomic_write_file_observed(
    db: &mut ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::AtomicWriteFileBudget,
    observer: &mut dyn AtomicWriteObserver,
) -> Result<(), AtomicWriteFileFailure> {
    write_file(db, service_data, buf, Some(budget), observer)
}

fn write_file(
    db: &mut ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: Option<crate::server::AtomicWriteFileBudget>,
    observer: &mut dyn AtomicWriteObserver,
) -> Result<(), AtomicWriteFileFailure> {
    use bacnet_services::file::{AtomicWriteFileRequest, FileWriteAccessMethod};

    let request =
        AtomicWriteFileRequest::decode(service_data).map_err(Error::into_request_reject)?;

    // Wire decoding enforces record cardinality. Keep this cross-check so a
    // future typed or internal request path cannot bypass the same pre-mutation
    // refusal.
    if let FileWriteAccessMethod::Record {
        record_count,
        file_record_data,
        ..
    } = &request.access
        && *record_count as usize != file_record_data.len()
    {
        return Err(Error::reject(RejectReason::MISSING_REQUIRED_PARAMETER).into());
    }

    let target = request.file_identifier;
    let result = match execute_write_file(db, request, buf, budget, observer) {
        Ok(()) => Ok(()),
        Err(AtomicWriteFileFailure::Service(error)) => Err(error),
        Err(AtomicWriteFileFailure::Budget) => return Err(AtomicWriteFileFailure::Budget),
    };
    observer.completed(db, target, &result);
    result.map_err(AtomicWriteFileFailure::Service)
}

fn execute_write_file(
    db: &mut ObjectDatabase,
    request: bacnet_services::file::AtomicWriteFileRequest,
    buf: &mut BytesMut,
    budget: Option<crate::server::AtomicWriteFileBudget>,
    observer: &mut dyn AtomicWriteObserver,
) -> Result<(), AtomicWriteFileFailure> {
    use bacnet_services::file::{AtomicWriteFileAck, FileWriteAccessMethod, FileWriteAckMethod};

    let file = request.file_identifier;

    if request.file_identifier.object_type() != ObjectType::FILE {
        return Err(inconsistent_object_type().into());
    }

    let object = db
        .get_mut(&request.file_identifier)
        .ok_or_else(unknown_object)?;

    // Clause 14.2 Service Procedure, first step: reject an inaccessible
    // File object before its properties are
    // consulted; an object without storage is that case.
    if object.file_storage().is_none() {
        return Err(file_access_denied().into());
    }

    // Clause 14.2.4.1 rejects writes to read-only files. Reading the property
    // fails closed, as the access-method gate below does: a missing,
    // undecodable, or non-BOOLEAN Read_Only is treated as read-only rather
    // than as permission to write.
    match object.read_property(PropertyIdentifier::READ_ONLY, None) {
        Ok(PropertyValue::Boolean(false)) => {}
        _ => return Err(file_access_denied().into()),
    }

    // Clause 14.2: refuse a mismatched access method before any mutation or
    // ACK encoding, preserving the existing READ_ONLY precedence. The
    // request CHOICE maps semantically — Stream means STREAM_ACCESS, Record
    // means RECORD_ACCESS — never by CHOICE tag number.
    let expected = match &request.access {
        FileWriteAccessMethod::Stream { .. } => ObjectFileAccessMethod::STREAM_ACCESS,
        FileWriteAccessMethod::Record { .. } => ObjectFileAccessMethod::RECORD_ACCESS,
    };
    validate_file_access_method(object, expected)?;

    if object.file_storage_mut().is_none() && !observer.writes(db, &file) {
        return Err(file_access_denied().into());
    }

    match request.access {
        FileWriteAccessMethod::Stream {
            file_start_position,
            file_data,
        } => {
            let start = write_start(file_start_position)?;
            if budget.is_some_and(|b| file_data.len() > b.max_stream_payload_octets) {
                return Err(AtomicWriteFileFailure::Budget);
            }
            // A File only the observer may write is written by it, or
            // refused; it lends no storage of its own to write.
            let actual = match observer.commit_stream(db, file, start, &file_data) {
                Some(written) => written?,
                None => file_storage(db, &file)?.write_stream(start, &file_data)?,
            };
            let ack = AtomicWriteFileAck {
                access: FileWriteAckMethod::Stream {
                    file_start_position: ack_position(actual)?,
                },
            };
            ack.encode(buf);
            Ok(())
        }
        FileWriteAccessMethod::Record {
            file_start_record,
            file_record_data,
            ..
        } => {
            let start = write_start(file_start_record)?;
            if budget.is_some_and(|b| {
                file_record_data.len() > b.max_records
                    || !record_payload_fits(
                        file_record_data.iter().map(Vec::len),
                        b.max_record_payload_bytes,
                    )
            }) {
                return Err(AtomicWriteFileFailure::Budget);
            }
            let actual = file_storage(db, &file)?.write_records(start, &file_record_data)?;
            let ack = AtomicWriteFileAck {
                access: FileWriteAckMethod::Record {
                    file_start_record: ack_position(actual)?,
                },
            };
            ack.encode(buf);
            Ok(())
        }
    }
}

/// The storage of the File at `file` to write, which the caller has found
/// there under the guard it still holds.
fn file_storage<'a>(
    db: &'a mut ObjectDatabase,
    file: &ObjectIdentifier,
) -> Result<&'a mut dyn bacnet_objects::file::FileStorage, Error> {
    db.get_mut(file)
        .and_then(|object| object.file_storage_mut())
        .ok_or_else(file_access_denied)
}

/// Map a request's 'File Start Position' / 'File Start Record' to a write
/// start: -1 is the Clauses 14.2.2.2 / 14.2.2.3 append sentinel, other
/// negatives are invalid, and the ACK later carries the position actually
/// written.
fn write_start(requested: i32) -> Result<FileWriteStart, Error> {
    match requested {
        -1 => Ok(FileWriteStart::Append),
        position => u64::try_from(position)
            .map(FileWriteStart::At)
            .map_err(|_| invalid_file_start_position()),
    }
}

/// Checked sum, stopping at the first excess without examining later lengths.
fn record_payload_fits(lengths: impl IntoIterator<Item = usize>, cap: usize) -> bool {
    let mut total = 0usize;
    for len in lengths {
        let Some(next) = total.checked_add(len).filter(|&next| next <= cap) else {
            return false;
        };
        total = next;
    }
    true
}

#[cfg(test)]
mod write_budget_arithmetic {
    use super::record_payload_fits;

    #[test]
    fn atomic_write_file_checked_sum_and_early_stop() {
        assert!(record_payload_fits([0, usize::MAX], usize::MAX));
        assert!(!record_payload_fits([usize::MAX, 1], usize::MAX));
        assert!(record_payload_fits([2, 3, 0], 5));
        assert!(!record_payload_fits([2, 3], 4));
        assert!(!record_payload_fits(
            std::iter::once(6).chain(std::iter::from_fn(|| panic!("past excess"))),
            5
        ));
    }
}
