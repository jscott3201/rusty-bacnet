use super::ScheduleObject;
use alloc::borrow::Cow;

use bacnet_types::enums::PropertyIdentifier as P;

use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead},
    PropertyMetadata,
    PropertyWriteCapability::{Always, ReadOnly, WhenOutOfService},
};

// Preserve the legacy order, then append the already-readable writing priority.
// Weekly/exception schedules keep their optional base codes; both are implemented.
// No intrinsic reporting, so no Event_State and none of the rows that travel
// with it (Table 12-28 footnotes 2 and 3, #2961).
// Capabilities describe existing dispatch, not additional simulation write support.
// Write_Every_Scheduled_Action, Addendum 135-2020bv's row, comes last so
// that the rows without it are a prefix and both sets borrow one table
// (#2853). Its place says nothing: the standard gives Property_List no
// order.
const ROWS: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::OBJECT_IDENTIFIER, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::DESCRIPTION, Optional, None, Always),
    PropertyMetadata::new(P::OBJECT_TYPE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::PRESENT_VALUE, RequiredRead, None, WhenOutOfService),
    PropertyMetadata::new(P::SCHEDULE_DEFAULT, RequiredRead, None, Always),
    PropertyMetadata::new(P::WEEKLY_SCHEDULE, Optional, None, Always),
    PropertyMetadata::new(P::EXCEPTION_SCHEDULE, Optional, None, Always),
    PropertyMetadata::new(P::EFFECTIVE_PERIOD, RequiredRead, None, Always),
    PropertyMetadata::new(
        P::LIST_OF_OBJECT_PROPERTY_REFERENCES,
        RequiredRead,
        None,
        Always,
    ),
    PropertyMetadata::new(P::STATUS_FLAGS, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::RELIABILITY, RequiredRead, None, WhenOutOfService),
    PropertyMetadata::new(P::OUT_OF_SERVICE, RequiredRead, None, Always),
    PropertyMetadata::new(P::PRIORITY_FOR_WRITING, RequiredRead, None, Always),
    PropertyMetadata::new(P::PROPERTY_LIST, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::WRITE_EVERY_SCHEDULED_ACTION, Optional, None, Always),
];

/// The rows without Write_Every_Scheduled_Action: those of a Schedule in a
/// device claiming less than revision 24.
const BEFORE_24: &[PropertyMetadata] = ROWS.split_at(ROWS.len() - 1).0;

/// The rows of a Schedule with Write_Every_Scheduled_Action, or without.
pub(super) fn rows(write_every: bool) -> &'static [PropertyMetadata] {
    if write_every { ROWS } else { BEFORE_24 }
}

pub(super) fn for_object(object: &ScheduleObject) -> Cow<'_, [PropertyMetadata]> {
    Cow::Borrowed(rows(object.has_write_every_at(object.protocol_revision())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::HashSet;
    use crate::traits::BACnetObject;
    use bacnet_types::enums::{ErrorClass, ErrorCode};
    use bacnet_types::error::{Error, RemoteError};
    use bacnet_types::primitives::PropertyValue;

    fn assert_error(error: Error, expected: ErrorCode) {
        assert!(
            matches!(error, Error::Remote(RemoteError::Error { class, code })
                if class == ErrorClass::PROPERTY
                    && code == expected),
            "expected {expected:?}, got {error:?}"
        );
    }

    #[test]
    fn property_metadata_schedule_exact_sets_and_indexed_list() {
        let object = ScheduleObject::new(1, "SCH-1", PropertyValue::Real(72.0)).unwrap();
        let all = [
            P::OBJECT_IDENTIFIER,
            P::OBJECT_NAME,
            P::DESCRIPTION,
            P::OBJECT_TYPE,
            P::PRESENT_VALUE,
            P::SCHEDULE_DEFAULT,
            P::WEEKLY_SCHEDULE,
            P::EXCEPTION_SCHEDULE,
            P::EFFECTIVE_PERIOD,
            P::LIST_OF_OBJECT_PROPERTY_REFERENCES,
            P::STATUS_FLAGS,
            P::RELIABILITY,
            P::OUT_OF_SERVICE,
            P::PRIORITY_FOR_WRITING,
        ];
        let required = [
            P::OBJECT_IDENTIFIER,
            P::OBJECT_NAME,
            P::OBJECT_TYPE,
            P::PRESENT_VALUE,
            P::SCHEDULE_DEFAULT,
            P::EFFECTIVE_PERIOD,
            P::LIST_OF_OBJECT_PROPERTY_REFERENCES,
            P::STATUS_FLAGS,
            P::RELIABILITY,
            P::OUT_OF_SERVICE,
            P::PRIORITY_FOR_WRITING,
            P::PROPERTY_LIST,
        ];
        let metadata = object.property_metadata();
        assert!(matches!(metadata, Cow::Borrowed(_)));
        assert_eq!(metadata.len(), 15);
        assert_eq!(
            crate::test_rows::listed(&object.property_metadata()),
            crate::test_rows::listed_from(&all)
        );
        assert_eq!(
            crate::test_rows::required(&object.property_metadata()),
            required
        );
        assert_eq!(
            metadata
                .iter()
                .map(|row| row.property_identifier)
                .collect::<HashSet<_>>()
                .len(),
            metadata.len()
        );
        assert!(crate::creation::builtin_deleteable(
            object.object_identifier().object_type()
        ));
        assert!(!object.cov().is_some_and(|cov| cov.supports_subscribe_cov()));
        for row in metadata.iter() {
            assert_eq!(row.presence_condition, None);
            assert_eq!(
                row.conformance,
                if required.contains(&row.property_identifier) {
                    RequiredRead
                } else {
                    Optional
                }
            );
            object.read_property(row.property_identifier, None).unwrap();
        }
        // No intrinsic reporting, so no Event_State (#2961).
        assert_error(
            object.read_property(P::EVENT_STATE, None).unwrap_err(),
            ErrorCode::UNKNOWN_PROPERTY,
        );
        let wire: Vec<_> = all
            .iter()
            .filter(|&&p| !matches!(p, P::OBJECT_IDENTIFIER | P::OBJECT_NAME | P::OBJECT_TYPE))
            .map(|p| PropertyValue::Enumerated(p.to_raw()))
            .collect();
        assert_eq!(
            object.read_property(P::PROPERTY_LIST, None).unwrap(),
            PropertyValue::List(wire.clone())
        );
        assert_eq!(
            object.read_property(P::PROPERTY_LIST, Some(0)).unwrap(),
            PropertyValue::Unsigned(11)
        );
        for (index, value) in wire.iter().enumerate() {
            assert_eq!(
                object
                    .read_property(P::PROPERTY_LIST, Some(index as u32 + 1))
                    .unwrap(),
                *value
            );
        }
        for index in [13, u32::MAX] {
            assert_error(
                object
                    .read_property(P::PROPERTY_LIST, Some(index))
                    .unwrap_err(),
                ErrorCode::INVALID_ARRAY_INDEX,
            );
        }
    }

    #[test]
    fn property_metadata_schedule_write_capabilities_match_dispatch() {
        for out_of_service in [false, true] {
            let mut object = ScheduleObject::new(1, "SCH-1", PropertyValue::Real(72.0)).unwrap();
            object
                .write_property(
                    P::OUT_OF_SERVICE,
                    None,
                    PropertyValue::Boolean(out_of_service),
                    None,
                )
                .unwrap();
            let original = object.property_metadata().into_owned();
            for row in &original {
                let p = row.property_identifier;
                let capability = match p {
                    P::SCHEDULE_DEFAULT
                    | P::WEEKLY_SCHEDULE
                    | P::EXCEPTION_SCHEDULE
                    | P::EFFECTIVE_PERIOD
                    | P::LIST_OF_OBJECT_PROPERTY_REFERENCES
                    | P::PRIORITY_FOR_WRITING
                    | P::OUT_OF_SERVICE
                    | P::DESCRIPTION => Always,
                    P::PRESENT_VALUE | P::RELIABILITY => WhenOutOfService,
                    _ => ReadOnly,
                };
                assert_eq!(row.write_capability, capability, "{p:?}");
                assert_eq!(
                    crate::property_metadata::is_writable_property(&object, p),
                    capability.is_writable(),
                    "{p:?}"
                );
                let value = object.read_property(p, None).unwrap();
                let result = object.write_property(p, None, value, None);
                if capability == Always || (capability == WhenOutOfService && out_of_service) {
                    result.unwrap();
                } else {
                    assert_error(result.unwrap_err(), ErrorCode::WRITE_ACCESS_DENIED);
                }
            }
            // Schedule_Default retains its unconditional, untyped write route.
            for value in [
                PropertyValue::Null,
                PropertyValue::Boolean(true),
                PropertyValue::Real(65.0),
            ] {
                object
                    .write_property(P::SCHEDULE_DEFAULT, None, value.clone(), None)
                    .unwrap();
                assert_eq!(
                    object.read_property(P::SCHEDULE_DEFAULT, None).unwrap(),
                    value
                );
            }
            for p in [P::DESCRIPTION, P::OUT_OF_SERVICE] {
                assert_error(
                    object
                        .write_property(p, None, PropertyValue::Unsigned(1), None)
                        .unwrap_err(),
                    ErrorCode::INVALID_DATA_TYPE,
                );
            }
            for (value, error) in [
                (PropertyValue::Null, ErrorCode::INVALID_DATA_TYPE),
                (
                    PropertyValue::Enumerated(u32::MAX),
                    ErrorCode::VALUE_OUT_OF_RANGE,
                ),
            ] {
                assert_error(
                    object
                        .write_property(P::RELIABILITY, None, value, None)
                        .unwrap_err(),
                    if out_of_service {
                        error
                    } else {
                        ErrorCode::WRITE_ACCESS_DENIED
                    },
                );
            }
            assert_eq!(
                object.read_property(P::RELIABILITY, None).unwrap(),
                PropertyValue::Enumerated(0)
            );
            for p in [
                P::PRIORITY_ARRAY,
                P::RELINQUISH_DEFAULT,
                P::RELIABILITY_EVALUATION_INHIBIT,
                P::ALL,
            ] {
                assert!(!crate::property_metadata::is_writable_property(&object, p));
                assert_error(
                    object.read_property(p, None).unwrap_err(),
                    ErrorCode::UNKNOWN_PROPERTY,
                );
                assert_error(
                    object
                        .write_property(p, None, PropertyValue::Null, None)
                        .unwrap_err(),
                    ErrorCode::UNKNOWN_PROPERTY,
                );
            }
            assert_eq!(object.property_metadata().as_ref(), original);
        }
    }

    #[test]
    fn property_metadata_schedule_stays_stable_across_reliability_simulation() {
        use bacnet_types::enums::Reliability;

        let mut object = ScheduleObject::new(1, "SCH-1", PropertyValue::Null).unwrap();
        let original = object.property_metadata().into_owned();
        let evaluated = Reliability::CONFIGURATION_ERROR;
        let simulated = Reliability::NO_FAULT_DETECTED.to_raw();
        object
            .reliability_eval()
            .unwrap()
            .set_reliability(evaluated)
            .unwrap();
        object
            .write_property(P::OUT_OF_SERVICE, None, PropertyValue::Boolean(true), None)
            .unwrap();
        object
            .write_property(
                P::RELIABILITY,
                None,
                PropertyValue::Enumerated(simulated),
                None,
            )
            .unwrap();
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(simulated)
        );
        assert_error(
            object
                .reliability_eval()
                .unwrap()
                .set_reliability(evaluated)
                .unwrap_err(),
            ErrorCode::WRITE_ACCESS_DENIED,
        );
        // Repeated OOS writes must not replace the saved evaluated Reliability.
        object
            .write_property(P::OUT_OF_SERVICE, None, PropertyValue::Boolean(true), None)
            .unwrap();
        // Refused array writes while the client owns Reliability.
        for (p, index, error) in [
            (P::WEEKLY_SCHEDULE, 0, ErrorCode::WRITE_ACCESS_DENIED),
            (P::WEEKLY_SCHEDULE, 1, ErrorCode::INVALID_DATA_ENCODING),
            (P::WEEKLY_SCHEDULE, u32::MAX, ErrorCode::INVALID_ARRAY_INDEX),
            (P::EXCEPTION_SCHEDULE, 0, ErrorCode::INVALID_DATA_TYPE),
            (P::EXCEPTION_SCHEDULE, 1, ErrorCode::INVALID_ARRAY_INDEX),
            (
                P::EXCEPTION_SCHEDULE,
                u32::MAX,
                ErrorCode::INVALID_ARRAY_INDEX,
            ),
        ] {
            assert!(crate::property_metadata::is_array_property(&object, p));
            assert_error(
                object
                    .write_property(p, Some(index), PropertyValue::List(vec![]), None)
                    .unwrap_err(),
                error,
            );
        }
        assert_eq!(object.property_metadata().as_ref(), original);
        object
            .write_property(P::OUT_OF_SERVICE, None, PropertyValue::Boolean(false), None)
            .unwrap();
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(evaluated.to_raw())
        );
        assert_error(
            object
                .write_property(
                    P::RELIABILITY,
                    None,
                    PropertyValue::Enumerated(simulated),
                    None,
                )
                .unwrap_err(),
            ErrorCode::WRITE_ACCESS_DENIED,
        );
        assert_eq!(object.property_metadata().as_ref(), original);
    }
}
