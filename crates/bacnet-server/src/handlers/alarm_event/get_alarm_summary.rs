//! GetAlarmSummary service handler.
//!
//! One file per service so the Batch 4 handler PRs do not serialize
//! on a single module.
//!
//! A request reads the objects the database's event index gives it
//! (`ObjectDatabase::event_walk`, #2920), in identifier order, which is
//! the order of its answer. Until #2920 it read every object in the
//! database's own order, which differed from one process to the next.

use super::super::*;
use bacnet_objects::property_metadata::has_property;
use bacnet_objects::traits::BACnetObject;
use bacnet_types::bitstring::EventTransitionBits;
use bacnet_types::enums::NotifyType;

const ALARM_SUMMARY_SIGNATURE: [PropertyIdentifier; 3] = [
    PropertyIdentifier::EVENT_STATE,
    PropertyIdentifier::NOTIFY_TYPE,
    PropertyIdentifier::ACKED_TRANSITIONS,
];

struct AlarmSummaryProjection {
    object_identifier: ObjectIdentifier,
    event_state: EventState,
    acknowledged_transitions: EventTransitionBits,
}

enum AlarmSummaryProjectionResult {
    NotEventInitiating,
    Excluded,
    Projected(AlarmSummaryProjection),
}

impl AlarmSummaryProjection {
    fn read(object: &dyn BACnetObject) -> Result<AlarmSummaryProjectionResult, Error> {
        let advertised = object.property_metadata();
        if !ALARM_SUMMARY_SIGNATURE
            .iter()
            .all(|&property| has_property(&advertised, property))
        {
            return Ok(AlarmSummaryProjectionResult::NotEventInitiating);
        }

        let object_identifier = object.object_identifier();
        if has_property(&advertised, PropertyIdentifier::EVENT_DETECTION_ENABLE) {
            match read_required(
                object,
                object_identifier,
                PropertyIdentifier::EVENT_DETECTION_ENABLE,
            )? {
                PropertyValue::Boolean(false) => return Ok(AlarmSummaryProjectionResult::Excluded),
                PropertyValue::Boolean(true) => {}
                _ => {
                    return Err(operational_problem(
                        object_identifier,
                        "Event_Detection_Enable is not Boolean",
                    ));
                }
            }
        }

        let event_state = EventState::from_raw(read_enumerated(
            object,
            object_identifier,
            PropertyIdentifier::EVENT_STATE,
        )?);
        if event_state == EventState::NORMAL {
            return Ok(AlarmSummaryProjectionResult::Excluded);
        }

        let notify_type =
            read_enumerated(object, object_identifier, PropertyIdentifier::NOTIFY_TYPE)?;
        if notify_type != NotifyType::ALARM.to_raw() {
            return Ok(AlarmSummaryProjectionResult::Excluded);
        }

        let acknowledged_transitions = read_acknowledged_transitions(object, object_identifier)?;
        Ok(AlarmSummaryProjectionResult::Projected(Self {
            object_identifier,
            event_state,
            acknowledged_transitions,
        }))
    }
}

/// The objects a request reads, in identifier order: the ones the
/// database's event index gives or, as the reference the index is tested
/// against, every object.
pub(super) fn walked(
    db: &ObjectDatabase,
    with_quiet: bool,
    every_object: bool,
) -> Vec<(ObjectIdentifier, &dyn BACnetObject)> {
    if every_object {
        let mut every: Vec<_> = db.iter_objects().collect();
        every.sort_unstable_by_key(|&(oid, _)| oid);
        every
    } else {
        db.event_objects(with_quiet)
    }
}

/// Handle a GetAlarmSummary request.
///
/// Clause 13.10 summarizes alarms only: objects with Notify_Type ALARM that
/// are currently out of NORMAL. As a local strict-projection policy,
/// malformed advertised candidate fields fail the service instead of being
/// replaced with fabricated values.
#[cfg(test)]
pub(crate) fn handle_get_alarm_summary(
    db: &ObjectDatabase,
    buf: &mut BytesMut,
) -> Result<(), Error> {
    use bacnet_services::alarm_summary::{AlarmSummaryEntry, GetAlarmSummaryAck};

    let mut entries = Vec::new();
    for oid in db.event_walk(false) {
        let Some(object) = db.get(&oid) else {
            continue;
        };
        let projection = match AlarmSummaryProjection::read(object)? {
            AlarmSummaryProjectionResult::NotEventInitiating
            | AlarmSummaryProjectionResult::Excluded => continue,
            AlarmSummaryProjectionResult::Projected(projection) => projection,
        };
        entries.push(AlarmSummaryEntry {
            object_identifier: projection.object_identifier,
            alarm_state: projection.event_state,
            acknowledged_transitions: projection.acknowledged_transitions,
        });
    }

    let ack = GetAlarmSummaryAck { entries };
    ack.encode(buf);
    Ok(())
}

#[derive(Debug)]
pub(crate) enum AlarmSummaryFailure {
    Work,
    Bytes,
    Service(Error),
}

/// Transactional service encoding under the caller's database read guard.
pub(crate) fn handle_get_alarm_summary_budgeted(
    db: &ObjectDatabase,
    buf: &mut BytesMut,
    budget: crate::server::GetAlarmSummaryBudget,
) -> Result<(), AlarmSummaryFailure> {
    budgeted(db, buf, budget, false)
}

/// [`handle_get_alarm_summary_budgeted`] reading every object of the
/// database instead of the ones its event index gives, and so with no
/// object limit: the reference the index is tested against.
#[cfg(test)]
pub(crate) fn handle_get_alarm_summary_reading_every_object(
    db: &ObjectDatabase,
    buf: &mut BytesMut,
    budget: crate::server::GetAlarmSummaryBudget,
) -> Result<(), AlarmSummaryFailure> {
    budgeted(db, buf, budget, true)
}

fn budgeted(
    db: &ObjectDatabase,
    buf: &mut BytesMut,
    budget: crate::server::GetAlarmSummaryBudget,
    every_object: bool,
) -> Result<(), AlarmSummaryFailure> {
    use bacnet_services::alarm_summary::{AlarmSummaryEntry, GetAlarmSummaryAck};

    // Every object the request would read, before ANY object callback or projection.
    if !every_object && db.event_walk(false).len() > budget.max_objects {
        return Err(AlarmSummaryFailure::Work);
    }
    let mut scratch = BytesMut::new();
    let mut entry_buf = BytesMut::new();
    for (_, object) in walked(db, false, every_object) {
        let projection =
            match AlarmSummaryProjection::read(object).map_err(AlarmSummaryFailure::Service)? {
                AlarmSummaryProjectionResult::NotEventInitiating
                | AlarmSummaryProjectionResult::Excluded => continue,
                AlarmSummaryProjectionResult::Projected(projection) => projection,
            };
        // Strict projection bounds this triple: object ID, u32 enum, three bits.
        // Reuse the service codec, retaining only one entry rather than the set.
        entry_buf.clear();
        GetAlarmSummaryAck {
            entries: vec![AlarmSummaryEntry {
                object_identifier: projection.object_identifier,
                alarm_state: projection.event_state,
                acknowledged_transitions: projection.acknowledged_transitions,
            }],
        }
        .encode(&mut entry_buf);
        if entry_buf.len() > budget.max_service_ack_bytes - scratch.len() {
            return Err(AlarmSummaryFailure::Bytes);
        }
        scratch.extend_from_slice(&entry_buf);
    }
    buf.extend_from_slice(&scratch);
    Ok(())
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

fn read_enumerated(
    object: &dyn BACnetObject,
    object_identifier: ObjectIdentifier,
    property: PropertyIdentifier,
) -> Result<u32, Error> {
    match read_required(object, object_identifier, property)? {
        PropertyValue::Enumerated(value) => Ok(value),
        _ => Err(operational_problem(
            object_identifier,
            format!("required property {property:?} is not Enumerated"),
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

fn operational_problem(
    object_identifier: ObjectIdentifier,
    detail: impl std::fmt::Display,
) -> Error {
    tracing::warn!(?object_identifier, reason = %detail, "GetAlarmSummary projection failed");
    Error::protocol(ErrorClass::DEVICE, ErrorCode::OPERATIONAL_PROBLEM)
}
