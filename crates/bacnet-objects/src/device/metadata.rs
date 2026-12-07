use super::DeviceObject;
use alloc::borrow::Cow;

use bacnet_types::enums::{PropertyIdentifier as P, ServiceSupported};

use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead},
    PropertyMetadata, PropertyPresenceCondition,
    PropertyWriteCapability::{Always, ReadOnly},
};

/// Present only on a Device that segments, which requires it (#2617).
const SEGMENTING: Option<PropertyPresenceCondition> = Some(PropertyPresenceCondition::Segmentation);
/// Present only on a Device with a clock, which keeps the date and time and
/// so requires Local_Date and Local_Time (#2959).
const CLOCK: Option<PropertyPresenceCondition> = Some(PropertyPresenceCondition::DeviceClock);
/// Present only on a Device with a clock. Executing UTCTimeSynchronization
/// requires both rows; [`for_object`] drops the condition from a Device
/// that doesn't execute it (#2959).
const UTC_SYNC: Option<PropertyPresenceCondition> =
    Some(PropertyPresenceCondition::UtcTimeSynchronization);
/// Present only on a Device that executes the subscription service the
/// list records, which requires it (#2959).
const COV_SERVICE: Option<PropertyPresenceCondition> =
    Some(PropertyPresenceCondition::CovSubscriptionService);
/// Present only on a Device that performs backup and restore, which
/// requires them (#2959).
const BACKUP: Option<PropertyPresenceCondition> = Some(PropertyPresenceCondition::BackupAndRestore);
/// Present only on a Device that reports audits, which requires them:
/// Table 12-13 footnote 20 ties all three audit rows to audit reporting
/// (#2960).
const AUDIT: Option<PropertyPresenceCondition> = Some(PropertyPresenceCondition::AuditReporting);

// The full implemented set, ordered by raw identifier. Conditional rows keep
// their optional base code; effective sets below select only readable rows.
const BASE: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::APDU_SEGMENT_TIMEOUT, Optional, SEGMENTING, ReadOnly),
    PropertyMetadata::new(P::APDU_TIMEOUT, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(
        P::APPLICATION_SOFTWARE_VERSION,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(P::DAYLIGHT_SAVINGS_STATUS, Optional, UTC_SYNC, ReadOnly),
    PropertyMetadata::new(P::DESCRIPTION, Optional, None, Always),
    PropertyMetadata::new(P::DEVICE_ADDRESS_BINDING, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::FIRMWARE_REVISION, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::LOCAL_DATE, Optional, CLOCK, ReadOnly),
    PropertyMetadata::new(P::LOCAL_TIME, Optional, CLOCK, ReadOnly),
    PropertyMetadata::new(P::MAX_APDU_LENGTH_ACCEPTED, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::MODEL_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::NUMBER_OF_APDU_RETRIES, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_IDENTIFIER, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_LIST, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_TYPE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(
        P::PROTOCOL_OBJECT_TYPES_SUPPORTED,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(P::PROTOCOL_SERVICES_SUPPORTED, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::PROTOCOL_VERSION, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SEGMENTATION_SUPPORTED, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::SYSTEM_STATUS, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::UTC_OFFSET, Optional, UTC_SYNC, ReadOnly),
    PropertyMetadata::new(P::VENDOR_IDENTIFIER, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::VENDOR_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::PROTOCOL_REVISION, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::ACTIVE_COV_SUBSCRIPTIONS, Optional, COV_SERVICE, ReadOnly),
    PropertyMetadata::new(P::DATABASE_REVISION, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::MAX_SEGMENTS_ACCEPTED, Optional, SEGMENTING, ReadOnly),
    PropertyMetadata::new(P::LAST_RESTART_REASON, Optional, None, ReadOnly),
    PropertyMetadata::new(P::PROPERTY_LIST, RequiredRead, None, ReadOnly),
    // Table 12-13 footnote 18: included below only for a declared Multiple
    // executor. The standalone value is empty; runtime views own live state.
    PropertyMetadata::new(
        P::ACTIVE_COV_MULTIPLE_SUBSCRIPTIONS,
        Optional,
        COV_SERVICE,
        ReadOnly,
    ),
    PropertyMetadata::new(P::DEVICE_UUID, Optional, None, ReadOnly),
];

// Precompute clock/segment base sets without caching clock availability.
// Declared-service filtering below allocates only for narrower COV profiles.
const fn effective<const N: usize>(clock: bool, segments: bool) -> [PropertyMetadata; N] {
    let mut rows = [BASE[0]; N];
    let mut source = 0;
    let mut target = 0;
    while source < BASE.len() {
        let property = BASE[source].property_identifier;
        let clock_row = matches!(
            property,
            P::LOCAL_DATE | P::LOCAL_TIME | P::UTC_OFFSET | P::DAYLIGHT_SAVINGS_STATUS
        );
        let segment_row = matches!(property, P::MAX_SEGMENTS_ACCEPTED | P::APDU_SEGMENT_TIMEOUT);
        if (!clock_row || clock) && (!segment_row || segments) {
            rows[target] = BASE[source];
            target += 1;
        }
        source += 1;
    }
    assert!(target == N);
    rows
}

const CLOCKLESS: &[PropertyMetadata] = &effective::<26>(false, false);
const CLOCKLESS_SEGMENTED: &[PropertyMetadata] = &effective::<28>(false, true);
const CLOCKED: &[PropertyMetadata] = &effective::<30>(true, false);

pub(super) fn for_object(object: &DeviceObject) -> Cow<'_, [PropertyMetadata]> {
    let clock = object.clock_frame().is_some();
    let segments = object.properties.contains_key(&P::MAX_SEGMENTS_ACCEPTED);
    let base = match (clock, segments) {
        (false, false) => CLOCKLESS,
        (false, true) => CLOCKLESS_SEGMENTED,
        (true, false) => CLOCKED,
        (true, true) => BASE,
    };
    let mut rows = if base
        .iter()
        .all(|row| object.cov_property_present(row.property_identifier))
    {
        Cow::Borrowed(base)
    } else {
        Cow::Owned(
            base.iter()
                .copied()
                .filter(|row| object.cov_property_present(row.property_identifier))
                .collect(),
        )
    };
    // A clocked Device that doesn't execute UTCTimeSynchronization serves
    // the zone rows without footnote 4 requiring them.
    if clock && !object.executes(ServiceSupported::UTC_TIME_SYNCHRONIZATION) {
        for row in rows.to_mut() {
            if row.presence_condition == UTC_SYNC {
                row.presence_condition = None;
            }
        }
    }
    // A clock that takes a peer's zone writes makes both rows writable
    // (#2395).
    #[cfg(feature = "zone-writes")]
    if clock && object.zone_writable() {
        for row in rows.to_mut() {
            if matches!(
                row.property_identifier,
                P::UTC_OFFSET | P::DAYLIGHT_SAVINGS_STATUS
            ) {
                row.write_capability = Always;
            }
        }
    }
    if object.properties.contains_key(&P::BACKUP_AND_RESTORE_STATE) {
        rows.to_mut().extend([
            PropertyMetadata::new(P::BACKUP_FAILURE_TIMEOUT, Optional, BACKUP, Always),
            PropertyMetadata::new(P::CONFIGURATION_FILES, Optional, BACKUP, ReadOnly),
            PropertyMetadata::new(P::LAST_RESTORE_TIME, Optional, BACKUP, ReadOnly),
            PropertyMetadata::new(P::BACKUP_AND_RESTORE_STATE, Optional, BACKUP, ReadOnly),
        ]);
    }
    if object.audit_recipient_present() {
        rows.to_mut().extend([
            PropertyMetadata::new(P::AUDIT_LEVEL, Optional, AUDIT, Always),
            PropertyMetadata::new(P::AUDIT_NOTIFICATION_RECIPIENT, Optional, AUDIT, Always),
            PropertyMetadata::new(P::AUDITABLE_OPERATIONS, Optional, AUDIT, Always),
        ]);
    }
    // Table 12-13 footnote 21: a device with a BACnet/SC port has a
    // Device_UUID (#2852), declared by the identity or held by the database.
    if object.sc_device || object.sc_port_held {
        for row in rows.to_mut() {
            if row.property_identifier == P::DEVICE_UUID {
                row.presence_condition = Some(PropertyPresenceCondition::BacnetScDevice);
            }
        }
    }
    for row in object.profile.metadata() {
        rows.to_mut().push(row);
    }
    rows
}

#[cfg(test)]
#[path = "metadata_rows_tests.rs"]
mod rows_tests;
