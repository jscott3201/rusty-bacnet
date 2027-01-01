//! A forwarder's Port_Filter on a router (Clause 12.51.11, Table 12-58
//! footnote 1).
//!
//! The object can't tell how many ports its device has, so the server's
//! start does: it checks every forwarder's list against the router's ports,
//! then fills in the ones the application left out.

use crate::prelude::*;
use bacnet_types::constructed::BACnetPortPermission;
use bacnet_types::enums::{ObjectType, PropertyIdentifier};
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::PropertyValue;

use super::NotificationForwarderObject;
use super::selection::permissions;
use crate::database::ObjectDatabase;
use crate::host::ForwarderPorts;
use crate::traits::{BACnetObject, ObjectStorageAccess};

impl NotificationForwarderObject {
    /// Port_Filter for a device with `ports` router ports, or none for 0.
    /// A list the application set stays. One an earlier start filled in
    /// stays, with what was written to it, while it still names these
    /// ports, and is made again otherwise.
    fn start_on_router_ports(&mut self, ports: u8) {
        self.on_a_router = ports > 0;
        if let Some(held) = &self.port_filter {
            let same = held.iter().map(|held| held.port_id).eq(1..=ports);
            if !self.port_filter_filled || (same && self.on_a_router) {
                return;
            }
        }
        self.port_filter_filled = self.on_a_router;
        self.port_filter = self.on_a_router.then(|| {
            (1..=ports)
                .map(|port_id| BACnetPortPermission {
                    port_id,
                    enabled: true,
                })
                .collect()
        });
    }
}

/// Refuse `object`, if it is a Notification Forwarder whose Port_Filter
/// doesn't name each of `ports` router ports exactly once:
/// [`ForwarderPorts::check_forwarder_ports`] for one object, which a start
/// can ask before a database holds it.
pub fn check_forwarder_ports(
    object: &(dyn BACnetObject + 'static),
    ports: u8,
) -> Result<(), Error> {
    if object.object_identifier().object_type() != ObjectType::NOTIFICATION_FORWARDER {
        return Ok(());
    }
    let stored = object.as_stored_any(ObjectStorageAccess(()));
    check(object, stored.downcast_ref(), ports)
}

/// Check `forwarder`, which is `built_in` unless its type is the
/// application's own.
fn check(
    forwarder: &dyn BACnetObject,
    built_in: Option<&NotificationForwarderObject>,
    ports: u8,
) -> Result<(), Error> {
    if ports == 0 || built_in.is_some_and(|built_in| built_in.port_filter_filled) {
        return Ok(());
    }
    // Without the property a forwarder takes from every port.
    match forwarder.read_property(PropertyIdentifier::PORT_FILTER, None) {
        Ok(value) if !names_each_port_once(&value, ports) => Err(Error::InvalidConfig(
            Refusal::new(
                "Notification Forwarder {}: on a router its Port_Filter has to name each \
                 router port once, Port IDs 1 to {}; leave it out to have it filled in",
            )
            .with_values(
                forwarder.object_identifier().instance_number().into(),
                ports.into(),
            ),
        )),
        _ => Ok(()),
    }
}

impl ForwarderPorts for ObjectDatabase {
    fn check_forwarder_ports(&self, ports: u8) -> Result<(), Error> {
        for oid in self.find_by_type(ObjectType::NOTIFICATION_FORWARDER) {
            if let Some(forwarder) = self.get(&oid) {
                check(forwarder, self.stored_as(&oid), ports)?;
            }
        }
        Ok(())
    }

    fn set_forwarder_ports(&mut self, ports: u8) {
        for oid in self.find_by_type(ObjectType::NOTIFICATION_FORWARDER) {
            if let Some(forwarder) = self.stored_as_mut::<NotificationForwarderObject>(&oid) {
                forwarder.start_on_router_ports(ports);
            }
        }
    }
}

/// Whether a served Port_Filter names Port IDs 1 to `ports`, each once, in
/// any order, and nothing else.
fn names_each_port_once(value: &PropertyValue, ports: u8) -> bool {
    let Some(mut named) = permissions(value)
        .map(|permission| permission.map(|permission| permission.port_id))
        .collect::<Option<Vec<u8>>>()
    else {
        return false;
    };
    named.sort_unstable();
    named.into_iter().eq(1..=ports)
}
