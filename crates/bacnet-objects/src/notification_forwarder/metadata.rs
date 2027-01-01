use super::NotificationForwarderObject;
use alloc::borrow::Cow;

use bacnet_types::enums::PropertyIdentifier as P;

use crate::property_metadata::{
    PropertyConformance::{Optional, RequiredRead, RequiredWrite},
    PropertyMetadata,
    PropertyWriteCapability::{Always, ReadOnly},
};

// Table 12-58 order. Reliability is always NO_FAULT_DETECTED, so it needs no
// write route (Clause 12.51.7). Port_Filter is present when the application
// configures it, and on a router, where the server's start fills it in
// (`router_ports`). Footnote 1 requires it there, and nowhere else.
const ROWS: &[PropertyMetadata] = &[
    PropertyMetadata::new(P::OBJECT_IDENTIFIER, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_NAME, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OBJECT_TYPE, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::DESCRIPTION, Optional, None, Always),
    PropertyMetadata::new(P::STATUS_FLAGS, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::RELIABILITY, RequiredRead, None, ReadOnly),
    PropertyMetadata::new(P::OUT_OF_SERVICE, RequiredRead, None, Always),
    PropertyMetadata::new(P::RECIPIENT_LIST, RequiredRead, None, Always),
    PropertyMetadata::new(P::SUBSCRIBED_RECIPIENTS, RequiredWrite, None, Always),
    PropertyMetadata::new(P::PROCESS_IDENTIFIER_FILTER, RequiredRead, None, Always),
    PropertyMetadata::new(P::PORT_FILTER, Optional, None, Always),
    PropertyMetadata::new(P::LOCAL_FORWARDING_ONLY, RequiredRead, None, Always),
    PropertyMetadata::new(P::PROPERTY_LIST, RequiredRead, None, ReadOnly),
];

/// Port_Filter's row on a router (Table 12-58, footnote 1).
const ON_A_ROUTER: PropertyMetadata =
    PropertyMetadata::new(P::PORT_FILTER, RequiredRead, None, Always);

pub(super) fn for_object(object: &NotificationForwarderObject) -> Cow<'_, [PropertyMetadata]> {
    if object.port_filter.is_some() && !object.on_a_router {
        return Cow::Borrowed(ROWS);
    }
    Cow::Owned(
        ROWS.iter()
            .copied()
            .filter_map(|row| match row.property_identifier {
                P::PORT_FILTER if object.port_filter.is_none() => None,
                P::PORT_FILTER => Some(ON_A_ROUTER),
                _ => Some(row),
            })
            .collect(),
    )
}
