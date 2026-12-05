//! GetEnrollmentSummary service handler.
//!
//! A request reads the objects the database's event index gives it
//! (`ObjectDatabase::event_walk`, #2920), in identifier order, which is
//! the order of its answer. An object in NORMAL with every transition
//! acknowledged is read only when the request's acknowledgment and
//! event-state filters admit one. The walk can still include such an object
//! (one that doesn't say where it stands, or the one last borrowed
//! mutably), so the handler leaves it out itself, before its Notification
//! Class is resolved: it never fails the request over its class, whether
//! the walk included it or not. The same goes for a quiet object the
//! event-type filter or the notification-class filter leaves out: both are
//! known from the object alone. The priority and enrollment filters need
//! the resolved class, so a quiet object only they would leave out still
//! fails the request when its class is missing, as one in the answer does.
//! Every other object is projected strictly, as before.

use super::super::*;
use bacnet_objects::event::{EnrollmentSummaryCapability, EventTransition};
use bacnet_objects::notification_class::resolve_enrollment_summary_class_internal;
use bacnet_objects::property_metadata::has_property;
use bacnet_objects::traits::BACnetObject;
use bacnet_services::enrollment_summary::{
    EnrollmentSummaryEntry, GetEnrollmentSummaryAck, GetEnrollmentSummaryRequest,
};
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::{AcknowledgmentFilter, EnrollmentSummaryEventStateFilter};

/// Handle the deprecated GetEnrollmentSummary interoperability service.
///
/// Candidates opt in through object-owned event capability. Every mandatory
/// projected value is then read and validated strictly; a malformed candidate
/// fails DEVICE / OPERATIONAL_PROBLEM rather than fabricating a summary.
#[cfg(test)]
pub(crate) fn handle_get_enrollment_summary(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
) -> Result<(), Error> {
    let request =
        GetEnrollmentSummaryRequest::decode(service_data).map_err(Error::into_request_reject)?;
    let mut entries = Vec::new();
    visit_entries::<Error>(db, &request, false, |entry| {
        entries.push(entry);
        Ok(())
    })?;
    GetEnrollmentSummaryAck { entries }.encode(buf);
    Ok(())
}

#[derive(Debug)]
pub(crate) enum EnrollmentSummaryFailure {
    Work,
    Bytes,
    Service(Error),
}

impl From<Error> for EnrollmentSummaryFailure {
    fn from(error: Error) -> Self {
        Self::Service(error)
    }
}

/// Complete logical service ACK, transactional under the caller's database view.
pub(crate) fn handle_get_enrollment_summary_budgeted(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::GetEnrollmentSummaryBudget,
) -> Result<(), EnrollmentSummaryFailure> {
    budgeted(db, service_data, buf, budget, false)
}

/// [`handle_get_enrollment_summary_budgeted`] reading every object of the
/// database instead of the ones its event index gives, and so with no
/// object limit: the reference the index is tested against.
#[cfg(test)]
pub(crate) fn handle_get_enrollment_summary_reading_every_object(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::GetEnrollmentSummaryBudget,
) -> Result<(), EnrollmentSummaryFailure> {
    budgeted(db, service_data, buf, budget, true)
}

fn budgeted(
    db: &ObjectDatabase,
    service_data: &[u8],
    buf: &mut BytesMut,
    budget: crate::server::GetEnrollmentSummaryBudget,
    every_object: bool,
) -> Result<(), EnrollmentSummaryFailure> {
    // Preserve decoder errors even when the request cannot be admitted.
    let request =
        GetEnrollmentSummaryRequest::decode(service_data).map_err(Error::into_request_reject)?;
    if !every_object && db.event_walk(admits_quiet(&request)).len() > budget.max_objects {
        return Err(EnrollmentSummaryFailure::Work);
    }
    let mut scratch = BytesMut::new();
    let mut entry_buf = BytesMut::new();
    visit_entries::<EnrollmentSummaryFailure>(db, &request, every_object, |entry| {
        entry_buf.clear();
        // The ACK is a bare sequence: concatenated singleton encodings retain
        // the complete-service wire shape without retaining all entries.
        GetEnrollmentSummaryAck {
            entries: vec![entry],
        }
        .encode(&mut entry_buf);
        if entry_buf.len() > budget.max_service_ack_bytes - scratch.len() {
            return Err(EnrollmentSummaryFailure::Bytes);
        }
        scratch.extend_from_slice(&entry_buf);
        Ok(())
    })?;
    buf.extend_from_slice(&scratch);
    Ok(())
}

/// Whether the request's acknowledgment and event-state filters admit an
/// object in NORMAL with every transition acknowledged. When they don't,
/// the request reads none of the objects the index knows to be so.
fn admits_quiet(request: &GetEnrollmentSummaryRequest) -> bool {
    acknowledgment_matches(request.acknowledgment_filter, EventTransitionBits::all())
        && event_state_matches(request.event_state_filter, EventState::NORMAL)
}

fn visit_entries<E: From<Error>>(
    db: &ObjectDatabase,
    request: &GetEnrollmentSummaryRequest,
    every_object: bool,
    mut emit: impl FnMut(EnrollmentSummaryEntry) -> Result<(), E>,
) -> Result<(), E> {
    let admits_quiet = admits_quiet(request);
    for (_, object) in super::get_alarm_summary::walked(db, admits_quiet, every_object) {
        let Some(capability) = object
            .event_reporting()
            .and_then(|reporting| reporting.enrollment_summary_capability())
        else {
            continue;
        };
        let object_identifier = object.object_identifier();
        let advertised = object.property_metadata();

        if has_property(&advertised, PropertyIdentifier::EVENT_DETECTION_ENABLE) {
            match read_required(
                object,
                object_identifier,
                PropertyIdentifier::EVENT_DETECTION_ENABLE,
            )? {
                PropertyValue::Boolean(false) => continue,
                PropertyValue::Boolean(true) => {}
                _ => {
                    return Err(operational_problem(
                        object_identifier,
                        "Event_Detection_Enable is not Boolean",
                    )
                    .into());
                }
            }
        }

        let event_state = read_event_state(object, object_identifier)?;
        let acknowledged_transitions = read_acknowledged_transitions(object, object_identifier)?;
        let transition = latest_transition(
            capability,
            event_state,
            acknowledged_transitions,
            object_identifier,
        )?;
        // Before the class is resolved: see the module comment.
        let quiet = event_state == EventState::NORMAL && acknowledged_transitions.is_all();
        if quiet
            && (!admits_quiet
                || request
                    .event_type_filter
                    .is_some_and(|filter| filter != capability.event_type))
        {
            continue;
        }
        let notification_class = read_notification_class(object, object_identifier)?;
        if quiet
            && request
                .notification_class_filter
                .is_some_and(|filter| filter != notification_class)
        {
            continue;
        }
        let class_projection = resolve_enrollment_summary_class_internal(
            db,
            notification_class,
            transition,
            request
                .enrollment_filter
                .as_ref()
                .map(|filter| (&filter.recipient, filter.process_identifier)),
        )
        .map_err(|error| {
            operational_problem(
                object_identifier,
                format!("Notification Class {notification_class} projection failed: {error}"),
            )
        })?;

        if !acknowledgment_matches(request.acknowledgment_filter, acknowledged_transitions)
            || !event_state_matches(request.event_state_filter, event_state)
            || !class_projection.enrollment_member
            || request
                .event_type_filter
                .is_some_and(|filter| filter != capability.event_type)
            || request.priority_filter.is_some_and(|filter| {
                class_projection.priority < filter.min_priority
                    || class_projection.priority > filter.max_priority
            })
            || request
                .notification_class_filter
                .is_some_and(|filter| filter != notification_class)
        {
            continue;
        }

        emit(EnrollmentSummaryEntry {
            object_identifier,
            event_type: capability.event_type,
            event_state,
            priority: class_projection.priority,
            notification_class: Some(notification_class),
        })?;
    }

    Ok(())
}

fn latest_transition(
    capability: EnrollmentSummaryCapability,
    event_state: EventState,
    acknowledged_transitions: EventTransitionBits,
    object_identifier: ObjectIdentifier,
) -> Result<EventTransition, Error> {
    if let Some(transition) = capability.last_transition {
        return Ok(transition);
    }
    if event_state == EventState::NORMAL && acknowledged_transitions.is_all() {
        return Ok(EventTransition::ToNormal);
    }
    Err(operational_problem(
        object_identifier,
        "no committed transition and initial event invariants are inconsistent",
    ))
}

fn acknowledgment_matches(
    filter: AcknowledgmentFilter,
    acknowledged_transitions: EventTransitionBits,
) -> bool {
    match filter {
        AcknowledgmentFilter::ALL => true,
        AcknowledgmentFilter::ACKED => acknowledged_transitions.is_all(),
        AcknowledgmentFilter::NOT_ACKED => !acknowledged_transitions.is_all(),
        _ => unreachable!("request decoder rejects undefined acknowledgment filters"),
    }
}

fn event_state_matches(
    filter: Option<EnrollmentSummaryEventStateFilter>,
    event_state: EventState,
) -> bool {
    match filter {
        None => true,
        Some(filter) if filter == EnrollmentSummaryEventStateFilter::ALL => true,
        Some(filter) if filter == EnrollmentSummaryEventStateFilter::ACTIVE => {
            event_state != EventState::NORMAL
        }
        Some(filter) if filter == EnrollmentSummaryEventStateFilter::OFFNORMAL => {
            event_state == EventState::OFFNORMAL
        }
        Some(filter) if filter == EnrollmentSummaryEventStateFilter::FAULT => {
            event_state == EventState::FAULT
        }
        Some(filter) if filter == EnrollmentSummaryEventStateFilter::NORMAL => {
            event_state == EventState::NORMAL
        }
        Some(_) => false,
    }
}

fn read_required(
    object: &dyn BACnetObject,
    object_identifier: ObjectIdentifier,
    property: PropertyIdentifier,
) -> Result<PropertyValue, Error> {
    object.read_property(property, None).map_err(|error| {
        operational_problem(
            object_identifier,
            format!("required property {property:?} is unreadable: {error}"),
        )
    })
}

fn read_event_state(
    object: &dyn BACnetObject,
    object_identifier: ObjectIdentifier,
) -> Result<EventState, Error> {
    match read_required(object, object_identifier, PropertyIdentifier::EVENT_STATE)? {
        PropertyValue::Enumerated(value) => Ok(EventState::from_raw(value)),
        _ => Err(operational_problem(
            object_identifier,
            "Event_State is not Enumerated",
        )),
    }
}

fn read_acknowledged_transitions(
    object: &dyn BACnetObject,
    object_identifier: ObjectIdentifier,
) -> Result<EventTransitionBits, Error> {
    match read_required(
        object,
        object_identifier,
        PropertyIdentifier::ACKED_TRANSITIONS,
    )? {
        PropertyValue::BitString { unused_bits, data }
            if unused_bits == 5 && data.len() == 1 && data[0] & 0x1f == 0 =>
        {
            Ok(EventTransitionBits::from_bacnet(&data))
        }
        _ => Err(operational_problem(
            object_identifier,
            "Acked_Transitions is not a canonical three-bit BitString",
        )),
    }
}

fn read_notification_class(
    object: &dyn BACnetObject,
    object_identifier: ObjectIdentifier,
) -> Result<u32, Error> {
    match read_required(
        object,
        object_identifier,
        PropertyIdentifier::NOTIFICATION_CLASS,
    )? {
        PropertyValue::Unsigned(value) => u32::try_from(value).map_err(|_| {
            operational_problem(object_identifier, "Notification_Class exceeds Unsigned32")
        }),
        _ => Err(operational_problem(
            object_identifier,
            "Notification_Class is not Unsigned32",
        )),
    }
}

fn operational_problem(
    object_identifier: ObjectIdentifier,
    detail: impl std::fmt::Display,
) -> Error {
    tracing::warn!(?object_identifier, reason = %detail, "GetEnrollmentSummary projection failed");
    Error::protocol(ErrorClass::DEVICE, ErrorCode::OPERATIONAL_PROBLEM)
}
