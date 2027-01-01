//! The Audit Log capability: an Audit Log's retained records as
//! AuditLogQuery and ReadRange read them, its trusted local parent, and the
//! Audit notifications it takes.

use bacnet_types::constructed::BACnetDeviceObjectReference;
use bacnet_types::error::Error;

use super::not_supported;
use crate::audit::{AuditLogNotificationSink, AuditLogStorage};

/// An Audit Log whose records the host queries and fills.
///
/// The object returns itself from
/// [`BACnetObject::audit_log`](crate::traits::BACnetObject::audit_log), for
/// the queries the bundled server reads under a shared database guard, and
/// from
/// [`audit_log_mut`](crate::traits::BACnetObject::audit_log_mut) for the
/// parent a binding sets and the notifications the server stores under the
/// write guard. An object that lends one lends the other. The built-in
/// [`AuditLogObject`](crate::audit::AuditLogObject) lends it. An
/// application's own Audit Log type lends it too, to answer AuditLogQuery
/// and take the notifications a Reporter sends it. Forwarding to a parent
/// log is the built-in log's alone, lent through
/// [`BACnetObject::audit_log_forwarding`](crate::traits::BACnetObject::audit_log_forwarding)
/// (#2929).
pub trait AuditLog {
    /// The read-only query channel over the already-loaded retained
    /// records. It exposes no persistence, mutation or downcasting.
    fn storage(&self) -> &dyn AuditLogStorage;

    /// Set a trusted local parent Audit Log. This is no network property
    /// write: callers own configuration admission, and the server still
    /// validates the route. The default refuses with [`not_supported`].
    fn set_parent(&mut self, _parent: BACnetDeviceObjectReference) -> Result<(), Error> {
        Err(not_supported())
    }

    /// The receiver for Audit notifications. Implementations own their
    /// persistence transaction and leave memory unchanged when a batch
    /// can't be committed. The default has none: the log takes no
    /// notifications.
    fn notification_sink(&mut self) -> Option<&mut dyn AuditLogNotificationSink> {
        None
    }
}
