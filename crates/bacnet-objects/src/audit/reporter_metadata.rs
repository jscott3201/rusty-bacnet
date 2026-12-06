use alloc::borrow::Cow;
use bacnet_types::enums::PropertyIdentifier;

use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead},
    PropertyMetadata,
    PropertyPresenceCondition::AuditSendDelay,
    PropertyWriteCapability::{Always, ReadOnly},
};

pub(super) static AUDIT_REPORTER_PROPERTIES: &[PropertyMetadata] = &[
    PropertyMetadata::new(
        PropertyIdentifier::OBJECT_IDENTIFIER,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::OBJECT_NAME,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::OBJECT_TYPE,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(PropertyIdentifier::DESCRIPTION, Optional, None, Always),
    PropertyMetadata::new(
        PropertyIdentifier::STATUS_FLAGS,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::RELIABILITY,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::EVENT_STATE,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::AUDIT_LEVEL,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::AUDIT_SOURCE_REPORTER,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::AUDITABLE_OPERATIONS,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::AUDIT_PRIORITY_FILTER,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::ISSUE_CONFIRMED_NOTIFICATIONS,
        RequiredRead,
        None,
        ReadOnly,
    ),
    PropertyMetadata::new(
        PropertyIdentifier::PROPERTY_LIST,
        RequiredRead,
        None,
        ReadOnly,
    ),
];

pub(super) fn effective_properties(
    monitored_objects: bool,
    delay: bool,
) -> Cow<'static, [PropertyMetadata]> {
    if !monitored_objects && !delay {
        return Cow::Borrowed(AUDIT_REPORTER_PROPERTIES);
    }
    let mut rows = AUDIT_REPORTER_PROPERTIES.to_vec();
    // Only effective rows belong in metadata: absent is not an empty array.
    if monitored_objects {
        rows.insert(
            rows.len() - 1,
            PropertyMetadata::new(
                PropertyIdentifier::MONITORED_OBJECTS,
                Optional,
                None,
                ReadOnly,
            ),
        );
    }
    // A configured delay is the delaying of notifications Table 12-82
    // footnote 2 requires both rows for (#2959).
    if delay {
        for property in [
            PropertyIdentifier::MAXIMUM_SEND_DELAY,
            PropertyIdentifier::SEND_NOW,
        ] {
            rows.insert(
                rows.len() - 1,
                PropertyMetadata::new(property, Optional, Some(AuditSendDelay), Always),
            );
        }
    }
    Cow::Owned(rows)
}
