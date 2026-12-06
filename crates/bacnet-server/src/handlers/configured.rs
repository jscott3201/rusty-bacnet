//! The dispatcher's budgeted file, ReadRange and summary services with no
//! Device view, for test builds and the benchmarks outside this crate
//! (#2924). A running server answers these services through its
//! dispatcher, which runs the same functions under its database guard; the
//! unconfigured helpers that skipped the budgets are internal to the
//! crate's tests. Built only for tests and with the `test-support` feature.
//!
//! A request past its budget fails with the [`Error::abort`] whose reason
//! the dispatcher sends in its Abort PDU.

use bacnet_objects::database::ObjectDatabase;
use bacnet_types::enums::AbortReason;
use bacnet_types::error::Error;
use bytes::BytesMut;

use super::{
    AlarmSummaryFailure, AtomicReadFileFailure, AtomicWriteFileFailure, EnrollmentSummaryFailure,
    ReadRangeFailure,
};
use crate::server::{
    AtomicReadFileBudget, AtomicWriteFileBudget, GetAlarmSummaryBudget, GetEnrollmentSummaryBudget,
    ReadRangeBudget,
};

/// AtomicReadFile as the dispatcher answers it, within `budget`.
#[doc(hidden)]
pub fn handle_atomic_read_file_configured(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: AtomicReadFileBudget,
) -> Result<(), Error> {
    super::handle_atomic_read_file_budgeted(db, service_data, buf, budget).map_err(|failure| {
        match failure {
            AtomicReadFileFailure::Service(error) => error,
            AtomicReadFileFailure::Budget(reason) => Error::abort(reason),
        }
    })
}

/// AtomicWriteFile as the dispatcher answers it, within `budget`.
#[doc(hidden)]
pub fn handle_atomic_write_file_configured(
    db: &mut ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: AtomicWriteFileBudget,
) -> Result<(), Error> {
    super::handle_atomic_write_file_budgeted(db, service_data, buf, budget).map_err(|failure| {
        match failure {
            AtomicWriteFileFailure::Service(error) => error,
            AtomicWriteFileFailure::Budget => Error::abort(AbortReason::OUT_OF_RESOURCES),
        }
    })
}

/// ReadRange as the dispatcher answers it, within `budget`: the read
/// planned by `bacnet-device-core`, the window found, and the page encoded
/// item by item under the budget. The plan runs with no work limit, where
/// the dispatcher charges it to the request's. With no Device view, a
/// built-in Device's COV subscription lists read as the object holds them,
/// empty.
#[doc(hidden)]
pub fn handle_read_range_configured(
    db: &ObjectDatabase,
    service_data: &[u8],
    response: &mut BytesMut,
    budget: ReadRangeBudget,
) -> Result<(), Error> {
    super::handle_read_range_budgeted(db, service_data, response, budget).map_err(|failure| {
        match failure {
            ReadRangeFailure::Service(error) => error,
            ReadRangeFailure::Bytes => Error::abort(AbortReason::BUFFER_OVERFLOW),
            ReadRangeFailure::Work => Error::abort(AbortReason::OUT_OF_RESOURCES),
        }
    })
}

/// GetAlarmSummary as the dispatcher answers it, within `budget`, once the
/// request has passed the dispatcher's first check. The request has no
/// parameters, so this entry takes no request octets: the dispatcher's
/// refusal of a request that carries any is not run here.
#[doc(hidden)]
pub fn handle_get_alarm_summary_configured(
    db: &ObjectDatabase,
    buf: &mut BytesMut,
    budget: GetAlarmSummaryBudget,
) -> Result<(), Error> {
    super::handle_get_alarm_summary_budgeted(db, buf, budget).map_err(|failure| match failure {
        AlarmSummaryFailure::Service(error) => error,
        AlarmSummaryFailure::Bytes => Error::abort(AbortReason::BUFFER_OVERFLOW),
        AlarmSummaryFailure::Work => Error::abort(AbortReason::OUT_OF_RESOURCES),
    })
}

/// GetEnrollmentSummary as the dispatcher answers it, within `budget`.
#[doc(hidden)]
pub fn handle_get_enrollment_summary_configured(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: GetEnrollmentSummaryBudget,
) -> Result<(), Error> {
    super::handle_get_enrollment_summary_budgeted(db, service_data, buf, budget).map_err(
        |failure| match failure {
            EnrollmentSummaryFailure::Service(error) => error,
            EnrollmentSummaryFailure::Bytes => Error::abort(AbortReason::BUFFER_OVERFLOW),
            EnrollmentSummaryFailure::Work => Error::abort(AbortReason::OUT_OF_RESOURCES),
        },
    )
}
