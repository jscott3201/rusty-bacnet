use alloc::borrow::Cow;

use bacnet_types::enums::{PropertyIdentifier as P, Reliability};

use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead, RequiredWrite},
    PropertyMetadata,
    PropertyWriteCapability::{Always, ReadOnly},
};

use super::AuditLogObject;

// Canonical effective rows for Audit Log (type 61, Clause 12.64 Table 12-83).
// Order preserves the earlier row order, with Log_Buffer in its
// table position after Buffer_Size and Reliability in its position after
// Event_State; PROPERTY_LIST is appended last. Only
// implemented rows are described: table rows the object does not serve
// (intrinsic-reporting, Audit_Level, Tags, Profile_*) stay absent until
// dispatch exists. Every log serves Reliability, since every log has
// storage that can fail (#2921); one that forwards also reports its
// forwarding there. Log_Buffer is present but served only by ReadRange and
// AuditLogQuery, so ReadProperty and RPM answer it with READ_ACCESS_DENIED.
// Enable carries the table W code; Description carries the table O code and
// a write route. Buffer_Size keeps its table R code with a write route that
// Clause 12.64.9 opens only while Enable is FALSE (#1238); the capability
// names the route, not that gate.
const BASE: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::OBJECT_IDENTIFIER, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::DESCRIPTION, Optional, None, Always),
    PropertyMetadata::new(P::OBJECT_TYPE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::ENABLE, RequiredWrite, None, Always),
    PropertyMetadata::new(P::BUFFER_SIZE, RequiredRead, None, Always),
    crate::log_buffer::LOG_BUFFER_METADATA,
    PropertyMetadata::new(P::RECORD_COUNT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::TOTAL_RECORD_COUNT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::STATUS_FLAGS, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::EVENT_STATE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::RELIABILITY, Optional, None, ReadOnly),
    PropertyMetadata::new(P::PROPERTY_LIST, RequiredRead, None, ReadOnly),
];

pub(super) fn for_object(object: &AuditLogObject) -> Cow<'_, [PropertyMetadata]> {
    if object.forwarding.is_none() {
        return Cow::Borrowed(BASE);
    }
    let mut rows = BASE.to_vec();
    for p in [
        P::MEMBER_OF,
        P::DELETE_ON_FORWARD,
        P::ISSUE_CONFIRMED_NOTIFICATIONS,
    ] {
        rows.push(PropertyMetadata::new(p, Optional, None, ReadOnly));
    }
    Cow::Owned(rows)
}

impl AuditLogObject {
    /// The Reliability served (#2921): UNRELIABLE_OTHER while storage
    /// fails the log (it refuses records, or a damaged journal's copy is
    /// owed), which no value of Clause 12.64.7 names and which claims
    /// nothing false; else a forwarding log's own, else
    /// NO_FAULT_DETECTED. A storage fault wins over a forwarding one.
    pub(super) fn served_reliability(&self) -> Reliability {
        if self.store.storage_fault() {
            Reliability::UNRELIABLE_OTHER
        } else {
            self.forwarding
                .as_ref()
                .map_or(Reliability::NO_FAULT_DETECTED, |forwarding| {
                    forwarding.status().reliability()
                })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collections::HashSet;
    use std::sync::Arc;

    use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType};
    use bacnet_types::error::{Error, RemoteError};
    use bacnet_types::primitives::{Date, ObjectIdentifier, PropertyValue, Time};

    use crate::clock::{ClockFrame, ClockReader};
    use crate::host::AuditStatusUpdates;
    use crate::traits::BACnetObject;

    #[derive(Clone)]
    struct FixedClock(Option<ClockFrame>);

    impl ClockReader for FixedClock {
        fn read_clock(&self) -> Option<ClockFrame> {
            self.0
        }
    }

    fn frame() -> ClockFrame {
        ClockFrame {
            local_date: Date {
                year: 124,
                month: 2,
                day: 29,
                day_of_week: 4,
            },
            local_time: Time {
                hour: 12,
                minute: 0,
                second: 0,
                hundredths: 0,
            },
            utc_offset: 0,
            daylight_savings_status: false,
        }
    }

    fn log() -> AuditLogObject {
        AuditLogObject::new(
            1,
            "AL-1",
            4,
            super::super::test_support::memory(),
            crate::log_persistence::LockPolicy::Require,
        )
        .unwrap()
    }

    #[test]
    fn forwarding_properties_are_conditional_read_only_and_instance_owned() {
        use bacnet_types::constructed::BACnetDeviceObjectReference;
        use bacnet_types::enums::Reliability;
        let mut object = log();
        let parent = BACnetDeviceObjectReference {
            device_identifier: Some(ObjectIdentifier::new(ObjectType::DEVICE, 9).unwrap()),
            object_identifier: ObjectIdentifier::new(ObjectType::AUDIT_LOG, 2).unwrap(),
        };
        let properties = [
            P::MEMBER_OF,
            P::DELETE_ON_FORWARD,
            P::ISSUE_CONFIRMED_NOTIFICATIONS,
        ];
        // Reliability is every log's, for its storage (#2921).
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
        );
        for p in properties {
            assert!(!crate::property_metadata::has_property(
                &object.property_metadata(),
                p
            ));
            assert_error(
                object.read_property(p, None).unwrap_err(),
                ErrorCode::UNKNOWN_PROPERTY,
            );
        }
        object.set_member_of(Some(parent.clone()));
        for p in properties {
            assert!(crate::property_metadata::has_property(
                &object.property_metadata(),
                p
            ));
            assert!(!crate::property_metadata::is_writable_property(&object, p));
            assert_error(
                object
                    .write_property(p, None, PropertyValue::Null, None)
                    .unwrap_err(),
                ErrorCode::WRITE_ACCESS_DENIED,
            );
        }
        // Independent context-tagged DeviceObjectReference: [0] Device:9, [1] AuditLog:2.
        assert_eq!(
            object.read_property(P::MEMBER_OF, None).unwrap(),
            PropertyValue::ApplicationData(vec![0x0c, 0x02, 0, 0, 9, 0x1c, 0x0f, 0x40, 0, 2])
        );
        assert_eq!(
            object.read_property(P::DELETE_ON_FORWARD, None).unwrap(),
            PropertyValue::Boolean(false)
        );
        assert_eq!(
            object
                .read_property(P::ISSUE_CONFIRMED_NOTIFICATIONS, None)
                .unwrap(),
            PropertyValue::Boolean(true)
        );
        let old = object.audit_log().and_then(|log| log.forwarding()).unwrap();
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(Reliability::CONFIGURATION_ERROR.to_raw())
        );
        old.status().set_configured(true);
        let epoch = old.status().begin_delivery();
        old.status().complete_delivery(epoch, false);
        assert_eq!(
            object.read_property(P::STATUS_FLAGS, None).unwrap(),
            PropertyValue::BitString {
                unused_bits: 4,
                data: vec![0x40]
            }
        );
        object.set_member_of(Some(parent));
        let new = object.audit_log().and_then(|log| log.forwarding()).unwrap();
        new.status().set_configured(true);
        old.status().complete_delivery(epoch, false);
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
        );
        object.set_member_of(None);
        assert!(!crate::property_metadata::has_property(
            &object.property_metadata(),
            P::MEMBER_OF
        ));
    }

    fn assert_error(error: Error, expected: ErrorCode) {
        assert!(
            matches!(error, Error::Remote(RemoteError::Error { class, code })
                if class == ErrorClass::PROPERTY
                    && code == expected),
            "expected {expected:?}, got {error:?}"
        );
    }

    #[test]
    fn forwarding_parent_configuration_through_object_capability_is_opt_in() {
        use bacnet_types::constructed::BACnetDeviceObjectReference;
        let parent = BACnetDeviceObjectReference {
            device_identifier: Some(ObjectIdentifier::new(ObjectType::DEVICE, 9).unwrap()),
            object_identifier: ObjectIdentifier::new(ObjectType::AUDIT_LOG, 2).unwrap(),
        };
        let mut object: Box<dyn BACnetObject> = Box::new(log());
        object
            .audit_log_mut()
            .unwrap()
            .set_parent(parent.clone())
            .unwrap();
        assert_eq!(
            object
                .audit_log()
                .and_then(|log| log.forwarding())
                .unwrap()
                .parent(),
            &parent
        );
        assert_eq!(
            object.read_property(P::MEMBER_OF, None).unwrap(),
            PropertyValue::ApplicationData(vec![0x0c, 0x02, 0, 0, 9, 0x1c, 0x0f, 0x40, 0, 2])
        );
        assert!(!crate::property_metadata::is_writable_property(
            &*object,
            P::MEMBER_OF
        ));

        let mut other: Box<dyn BACnetObject> =
            Box::new(crate::binary::BinaryValueObject::new(1, "Other").unwrap());
        assert!(other.audit_log_mut().is_none());
        assert!(other.audit_log().is_none());
    }

    #[test]
    fn property_metadata_log_exact_sets_and_indexed_list() {
        let object = log();
        let all = [
            P::OBJECT_IDENTIFIER,
            P::OBJECT_NAME,
            P::DESCRIPTION,
            P::OBJECT_TYPE,
            P::ENABLE,
            P::BUFFER_SIZE,
            P::LOG_BUFFER,
            P::RECORD_COUNT,
            P::TOTAL_RECORD_COUNT,
            P::STATUS_FLAGS,
            P::EVENT_STATE,
            P::RELIABILITY,
        ];
        let required = [
            P::OBJECT_IDENTIFIER,
            P::OBJECT_NAME,
            P::OBJECT_TYPE,
            P::ENABLE,
            P::BUFFER_SIZE,
            P::LOG_BUFFER,
            P::RECORD_COUNT,
            P::TOTAL_RECORD_COUNT,
            P::STATUS_FLAGS,
            P::EVENT_STATE,
            P::PROPERTY_LIST,
        ];
        let metadata = object.property_metadata();
        assert!(matches!(metadata, Cow::Borrowed(_)));
        assert_eq!(metadata.len(), all.len() + 1);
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
            let expected = if row.property_identifier == P::ENABLE {
                RequiredWrite
            } else if required.contains(&row.property_identifier) {
                RequiredRead
            } else {
                Optional
            };
            assert_eq!(row.conformance, expected, "{:?}", row.property_identifier);
            assert_eq!(
                row.presence_condition, None,
                "{:?}",
                row.property_identifier
            );
            let read = object.read_property(row.property_identifier, None);
            if row.property_identifier == P::LOG_BUFFER {
                assert_error(read.unwrap_err(), ErrorCode::READ_ACCESS_DENIED);
            } else {
                read.unwrap();
            }
        }
        assert!(!required.contains(&P::DESCRIPTION));

        let wire: Vec<_> = all
            .iter()
            .filter(|&&p| !matches!(p, P::OBJECT_IDENTIFIER | P::OBJECT_NAME | P::OBJECT_TYPE))
            .map(|p| PropertyValue::Enumerated(p.to_raw()))
            .collect();
        assert_eq!(wire.len(), 9);
        assert!(crate::property_metadata::is_array_property(
            &object,
            P::PROPERTY_LIST
        ));
        assert_eq!(
            object.read_property(P::PROPERTY_LIST, None).unwrap(),
            PropertyValue::List(wire.clone())
        );
        assert_eq!(
            object.read_property(P::PROPERTY_LIST, Some(0)).unwrap(),
            PropertyValue::Unsigned(wire.len() as u64)
        );
        for (index, value) in wire.iter().enumerate() {
            assert_eq!(
                object
                    .read_property(P::PROPERTY_LIST, Some(index as u32 + 1))
                    .unwrap(),
                *value
            );
        }
        for index in [wire.len() as u32 + 1, u32::MAX] {
            assert_error(
                object
                    .read_property(P::PROPERTY_LIST, Some(index))
                    .unwrap_err(),
                ErrorCode::INVALID_ARRAY_INDEX,
            );
        }
    }

    #[test]
    fn property_metadata_log_write_capabilities_match_dispatch() {
        let mut object = log();
        let metadata = object.property_metadata().into_owned();
        for row in &metadata {
            let p = row.property_identifier;
            let writable = matches!(p, P::ENABLE | P::DESCRIPTION | P::BUFFER_SIZE);
            assert_eq!(
                row.write_capability,
                if writable { Always } else { ReadOnly },
                "{p:?}"
            );
            assert_eq!(
                crate::property_metadata::is_writable_property(&object, p),
                writable,
                "{p:?}"
            );
            if p == P::LOG_BUFFER {
                // Present but readable only by ReadRange; writes are denied.
                assert_error(
                    object
                        .write_property(p, None, PropertyValue::List(vec![]), None)
                        .unwrap_err(),
                    ErrorCode::WRITE_ACCESS_DENIED,
                );
                continue;
            }
            // Writing back the current value is a no-op success for Enable
            // and Description and needs no clock. Buffer_Size refuses every
            // write while Enable is TRUE, and read-only rows deny access.
            let before = object.read_property(p, None).unwrap();
            let result = object.write_property(p, None, before.clone(), None);
            if writable && p != P::BUFFER_SIZE {
                result.unwrap();
            } else {
                assert_error(result.unwrap_err(), ErrorCode::WRITE_ACCESS_DENIED);
            }
            assert_eq!(object.read_property(p, None).unwrap(), before);
        }
        for (property, value, error) in [
            (
                P::ENABLE,
                PropertyValue::Unsigned(0),
                ErrorCode::INVALID_DATA_TYPE,
            ),
            (
                P::DESCRIPTION,
                PropertyValue::Boolean(false),
                ErrorCode::INVALID_DATA_TYPE,
            ),
        ] {
            assert_error(
                object
                    .write_property(property, None, value, None)
                    .unwrap_err(),
                error,
            );
        }
        // The metadata fixes two legacy-default drifts: Object_Name is not
        // writable and Enable is, matching the write_property arms.
        assert!(!crate::property_metadata::is_writable_property(
            &object,
            P::OBJECT_NAME
        ));
        assert!(crate::property_metadata::is_writable_property(
            &object,
            P::ENABLE
        ));
        for p in [
            P::OBJECT_NAME,
            P::RECORD_COUNT,
            P::LOG_BUFFER,
            P::RELIABILITY,
        ] {
            assert!(!crate::property_metadata::is_writable_property(&object, p));
            assert_error(
                object
                    .write_property(p, None, PropertyValue::Null, None)
                    .unwrap_err(),
                ErrorCode::WRITE_ACCESS_DENIED,
            );
        }
        assert_error(
            object.read_property(P::LOG_BUFFER, None).unwrap_err(),
            ErrorCode::READ_ACCESS_DENIED,
        );
        // Every log serves Reliability, for its storage (#2921).
        assert_eq!(
            object.read_property(P::RELIABILITY, None).unwrap(),
            PropertyValue::Enumerated(Reliability::NO_FAULT_DETECTED.to_raw())
        );
        assert_eq!(object.property_metadata().as_ref(), metadata);
    }

    #[test]
    fn property_metadata_log_enable_write_round_trips_with_clock() {
        use bacnet_types::enums::ErrorClass;

        let mut object = log();
        let error = object
            .write_property(P::ENABLE, None, PropertyValue::Boolean(false), None)
            .unwrap_err();
        assert!(
            matches!(error, Error::Remote(RemoteError::Error { class, code })
                if class == ErrorClass::DEVICE
                    && code == ErrorCode::OPERATIONAL_PROBLEM),
            "expected DEVICE/OPERATIONAL_PROBLEM, got {error:?}"
        );
        assert!(object.log_enable());

        crate::traits::Timed::bind_clocks(
            &mut object,
            &crate::traits::Clocks {
                clock: Some(Arc::new(FixedClock(Some(frame())))),
                ..crate::traits::Clocks::default()
            },
        );
        object
            .write_property(P::ENABLE, None, PropertyValue::Boolean(false), None)
            .unwrap();
        assert!(!object.log_enable());
        object
            .write_property(P::ENABLE, None, PropertyValue::Boolean(true), None)
            .unwrap();
        assert!(object.log_enable());
        assert_eq!(
            object.read_property(P::TOTAL_RECORD_COUNT, None).unwrap(),
            PropertyValue::Unsigned(2)
        );
        assert_eq!(
            object.object_identifier().object_type(),
            ObjectType::AUDIT_LOG
        );
    }
}
