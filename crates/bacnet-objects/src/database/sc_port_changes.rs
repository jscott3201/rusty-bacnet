//! Changes to the BACnet/SC ports a database holds (#2852, design note
//! §6.4 and §6.5): the one way in for a write to a port's direct-connect
//! settings or Command, and for the activation of what waits. Each takes
//! an [`ScPortChange`], whose rules
//! [`network_port::sc_change`](crate::network_port) gives.
use super::*;
use crate::network_port::{ScPortChange, ScPortChangeKind, ScPortPending};
use bacnet_types::enums::PropertyIdentifier as P;
use bacnet_types::primitives::PropertyValue;

impl ObjectDatabase {
    /// Take the BACnet/SC ports held for the server that serves this
    /// database: the lease its change tokens borrow, or `None` when no
    /// such port is held. `activation` says whether the server answers
    /// ReinitializeDevice; without it the ports' rows stay read-only,
    /// since a written value could never take effect.
    ///
    /// One owner at a time: while the lease given for any of the ports is
    /// alive this gives `None` and changes nothing, so nothing that holds
    /// the database (a handler, application code) can take the ports from
    /// the server that serves them and mint tokens of its own. A new
    /// owner takes them once the earlier lease is dropped.
    #[doc(hidden)]
    pub fn own_sc_ports_internal(&mut self, activation: bool) -> Option<Arc<()>> {
        let ports = self.sc_port_oids();
        let owned = |oid| (self.builtin_sc_port(oid)).is_some_and(|port| port.sc_owned());
        if ports.is_empty() || ports.iter().any(owned) {
            return None;
        }
        let owner = Arc::new(());
        for oid in ports {
            if let Some(port) = self.builtin_sc_port_mut(&oid) {
                port.own_sc_internal(&owner, activation);
            }
        }
        Some(owner)
    }

    /// What a write of `value` to `property` of `oid` would change on a
    /// BACnet/SC port that takes the change now; `None` for anything else,
    /// which the object's own write answers. An error is the answer to a
    /// value such a port's row can never hold.
    #[doc(hidden)]
    pub fn sc_port_change_kind_internal(
        &self,
        oid: &ObjectIdentifier,
        property: P,
        value: &PropertyValue,
    ) -> Result<Option<ScPortChangeKind>, Error> {
        match self.builtin_sc_port(oid) {
            Some(port) => port.sc_change_kind(property, value),
            None => Ok(None),
        }
    }

    /// Make the change `change` allows: the write of `value` to `property`
    /// of `oid`. The target is judged again here, under the guard the
    /// caller holds: a token of another owner, or one that names another
    /// port, row or command value than this write touches, is refused with
    /// PROPERTY / WRITE_ACCESS_DENIED and changes nothing.
    #[doc(hidden)]
    pub fn apply_sc_port_change_internal(
        &mut self,
        change: ScPortChange<'_>,
        oid: &ObjectIdentifier,
        property: P,
        value: &PropertyValue,
    ) -> Result<(), Error> {
        let now = crate::clock::current_datetime(self.clocks.clock.as_deref());
        match self.builtin_sc_port_mut(oid) {
            Some(port) => port.apply_sc_change(change, property, value, now),
            None => Err(crate::common::write_access_denied_error()),
        }
    }

    /// The change generation of the BACnet/SC port `oid` now, whether or
    /// not values wait on it; `None` for anything else. An activation's
    /// check under the guard compares it with the one decided for.
    #[doc(hidden)]
    pub fn sc_port_generation_internal(&self, oid: &ObjectIdentifier) -> Option<u64> {
        self.builtin_sc_port(oid)?.sc_generation()
    }

    /// A copy of what waits on each BACnet/SC port, for an activation to
    /// decide on and check with no guard held; empty when nothing waits.
    #[doc(hidden)]
    pub fn sc_ports_pending_internal(&self) -> Vec<ScPortPending> {
        self.sc_port_oids()
            .iter()
            .filter_map(|oid| self.builtin_sc_port(oid)?.sc_pending())
            .collect()
    }

    /// Put what waits on the BACnet/SC port `change` names into effect, if
    /// the port's change generation is still `generation`, the one the
    /// activation was decided for. A generation that has moved, another
    /// owner's token or one for another port or kind is refused with
    /// SERVICES / SERVICE_REQUEST_DENIED; a link that refuses the values
    /// with PROPERTY / INVALID_CONFIGURATION_DATA. Either way they stay
    /// waiting and the link is not touched.
    #[doc(hidden)]
    pub fn activate_sc_port_changes_internal(
        &mut self,
        change: ScPortChange<'_>,
        port: &ObjectIdentifier,
        generation: u64,
    ) -> Result<(), Error> {
        match self.builtin_sc_port_mut(port) {
            Some(port) => port.activate_sc_changes(change, generation),
            None => Err(Error::protocol(
                ErrorClass::SERVICES,
                ErrorCode::SERVICE_REQUEST_DENIED,
            )),
        }
    }
}

#[cfg(test)]
#[path = "sc_port_changes_tests.rs"]
mod tests;
