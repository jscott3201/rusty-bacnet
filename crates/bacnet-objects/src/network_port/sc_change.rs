//! Changes to a BACnet/SC port's settings (#2852, design note §6.4 and
//! §6.5): the token a change must carry, the values that wait for
//! activation, and the port's Command.
//!
//! The settings decide whom the device connects to and accepts, so the
//! rule is kept where the state lives. The port's
//! [`write_property`](crate::traits::BACnetObject::write_property) refuses
//! every one of these rows, whoever calls it: a WriteProperty the server
//! has not decided on, an object writing for a peer (a Command's action
//! list, a Channel, a Schedule, a Timer), a handler or the application's
//! own local write. A change is made only by the database methods that
//! take an [`ScPortChange`], and consume it.
//!
//! **The token.** An [`ScPortChange`] is no secret and holds none: it
//! borrows the lease the database gave the server that serves it
//! ([`own_sc_ports_internal`](crate::database::ObjectDatabase::own_sc_ports_internal))
//! and names one port and one kind of change. The port compares the lease
//! with the one it was given, by the identity of the allocation
//! (`Arc::ptr_eq`), and the kind and port with what the change touches. So
//! a token can't be forged without the lease, which only that server
//! holds; it can't be replayed, since it is not `Clone`, is used up by the
//! method it is given to and can't outlive the borrow; and one made for
//! another port, row or command value is refused. There are no octets to
//! compare, so no comparison's timing says anything.
//!
//! **Pending values.** A write to SC_Direct_Connect_Initiate_Enable or
//! SC_Direct_Connect_Accept_Enable (Clause 12.56.Y18, Y19) waits: the row
//! reads the value written, Changes_Pending reads TRUE and the link keeps
//! working as it did (Clause 12.56.13). Writing the value in effect back
//! clears it. Every accepted write, publication and activation moves the
//! port's change generation on. An activation names the generation its
//! decision was made for, and is refused when the counter has moved, so
//! what goes into effect is exactly what was checked and allowed.
//! [`activate_network_port_changes`](crate::database::ObjectDatabase::activate_network_port_changes)
//! leaves these values waiting: they go into effect only through
//! [`activate_sc_port_changes_internal`](crate::database::ObjectDatabase::activate_sc_port_changes_internal).
//!
//! The rows take writes only on a port whose owner answers
//! ReinitializeDevice and whose link can change
//! ([`ScPortStatus::can_change`]); on any other they stay read-only, since
//! a written value could never take effect.
//!
//! **Command** (Clause 12.56.14) is served by such a port, with
//! Command_Validation_Result (Clause 12.56.Y28). VALIDATE_CHANGES has the
//! link check the waiting values, changing nothing, and records the
//! verdict; the property reads IDLE again before the write is answered.

use alloc::sync::{Arc, Weak};

use bacnet_encoding::constructed::sc_port::encode_health;
use bacnet_types::constructed::{BACnetHealth, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::{ErrorClass, ErrorCode, NetworkPortCommand, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, PropertyValue, Time};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{ScPortChanges, ScPortRefusal, ScPortStatus};
use bytes::BytesMut;

use super::NetworkPortObject;
use super::sc::ScPort;
use crate::common;
use crate::prelude::*;

/// What a change to a BACnet/SC port changes.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScPortChangeKind {
    /// SC_Direct_Connect_Initiate_Enable: whether the port initiates
    /// direct connections.
    DirectInitiate,
    /// SC_Direct_Connect_Accept_Enable: whether the port accepts them.
    DirectAccept,
    /// A write of this value to the port's Command.
    Command(NetworkPortCommand),
    /// Putting the port's waiting values into effect.
    Activate,
}

/// The right to make one change to one BACnet/SC port, made by the server
/// that serves the port, under the database guard, when it applies a
/// change it has decided on.
///
/// It is no secret and holds none: it borrows the lease the database gave
/// that server and names one port and one kind of change, and the port
/// checks both. It is not `Clone` and the database method it is given to
/// uses it up. The port's own `write_property` refuses the rows a token
/// changes, whoever calls it.
pub struct ScPortChange<'a> {
    owner: &'a Arc<()>,
    port: ObjectIdentifier,
    kind: ScPortChangeKind,
}

impl<'a> ScPortChange<'a> {
    /// The right to make the `kind` change to `port`, for the holder of
    /// `owner`, the lease
    /// [`own_sc_ports_internal`](crate::database::ObjectDatabase::own_sc_ports_internal)
    /// returned.
    #[doc(hidden)]
    pub fn new_internal(
        owner: &'a Arc<()>,
        port: ObjectIdentifier,
        kind: ScPortChangeKind,
    ) -> Self {
        Self { owner, port, kind }
    }
}

/// A BACnet/SC port's waiting values as an activation's first pass copies
/// them, to decide on and check with no database guard held.
#[doc(hidden)]
pub struct ScPortPending {
    /// The port.
    pub port: ObjectIdentifier,
    /// The port's change generation when the copy was made.
    pub generation: u64,
    /// Which settings wait.
    pub kinds: Vec<ScPortChangeKind>,
    changes: ScPortChanges,
    status: Option<Arc<dyn ScPortStatus>>,
}

impl ScPortPending {
    /// Have the link check the copied values, changing nothing.
    pub fn check(&self) -> Result<(), ScPortRefusal> {
        match &self.status {
            Some(status) => status.check(&self.changes),
            None => Err(ScPortRefusal::not_changeable()),
        }
    }
}

/// What a BACnet/SC port holds for its writable settings.
#[derive(Default)]
pub(super) struct ScChangeState {
    /// The lease of the server that may change the port; none until one
    /// takes it.
    owner: Weak<()>,
    /// Whether that server answers ReinitializeDevice, so a written value
    /// can take effect.
    activation: bool,
    /// The values written and waiting.
    pending: ScPortChanges,
    /// Whether an activation turned direct initiate off since the port
    /// was published.
    initiate_off: bool,
    /// The same for direct accept.
    accept_off: bool,
    /// Moves on with every accepted change to what waits.
    generation: u64,
    /// The verdict of the last VALIDATE_CHANGES; none before the first.
    validation: Option<BACnetHealth>,
}

impl ScChangeState {
    /// The port was published: its link runs with its own settings, and
    /// nothing written before waits any longer.
    pub(super) fn published(&mut self) {
        self.pending = ScPortChanges::default();
        self.initiate_off = false;
        self.accept_off = false;
        self.validation = None;
        // At the top of the counter nothing more is accepted (`moved_on`),
        // and what waited is gone, so a decision made earlier finds
        // nothing to put into effect.
        self.generation = self.generation.saturating_add(1);
    }

    /// The change generation after one more accepted change; a refusal at
    /// the top of the counter, where a later change could no longer be
    /// told from the one a decision was made for.
    fn moved_on(&self) -> Result<u64, Error> {
        self.generation.checked_add(1).ok_or_else(refused)
    }

    /// SC_Direct_Connect_Initiate_Enable as it reads: the value waiting,
    /// or the one in effect.
    pub(super) fn direct_initiate(&self) -> bool {
        self.pending.direct_initiate.unwrap_or(!self.initiate_off)
    }

    /// SC_Direct_Connect_Accept_Enable as it reads.
    pub(super) fn direct_accept(&self) -> bool {
        self.pending.direct_accept.unwrap_or(!self.accept_off)
    }

    /// Command_Validation_Result as it reads: no error before the first
    /// validation, with no time.
    pub(super) fn validation_result(&self) -> Result<PropertyValue, Error> {
        let healthy = BACnetHealth {
            timestamp: UNSPECIFIED_DATE_TIME,
            result: (ErrorClass::OBJECT, ErrorCode::SUCCESS),
            property: None,
            details: None,
        };
        let mut buf = BytesMut::new();
        encode_health(&mut buf, self.validation.as_ref().unwrap_or(&healthy))?;
        Ok(PropertyValue::ApplicationData(buf.to_vec()))
    }
}

/// The refusal of a change that carries no token for it.
fn refused() -> Error {
    common::write_access_denied_error()
}

impl ScPort {
    /// Whether the port takes changes: its owner activates them and its
    /// link can put them into effect.
    pub(super) fn takes_changes(&self) -> bool {
        self.changes.activation
            && self
                .status
                .as_ref()
                .is_some_and(|status| status.can_change())
    }

    /// Whether `owner` is the lease this port was given.
    fn owned_by(&self, owner: &Arc<()>) -> bool {
        (self.changes.owner.upgrade()).is_some_and(|current| Arc::ptr_eq(&current, owner))
    }
}

impl NetworkPortObject {
    /// Whether this is a BACnet/SC port that takes changes now: it serves
    /// its SC rows, its owner activates changes and its link can change.
    pub(crate) fn sc_takes_changes(&self) -> bool {
        self.claimed >= ProtocolRevision::R24 && self.sc_port().is_some_and(ScPort::takes_changes)
    }

    /// Whether values written to a BACnet/SC port wait for activation.
    pub(super) fn sc_changes_pending(&self) -> bool {
        (self.sc_port()).is_some_and(|sc| !sc.changes.pending.is_empty())
    }

    /// What a write of `value` to `property` would change, when the port
    /// takes that change now; `None` for any other row or port. A Command
    /// value that is no enumeration is the wrong datatype, whoever writes.
    pub(crate) fn sc_change_kind(
        &self,
        property: P,
        value: &PropertyValue,
    ) -> Result<Option<ScPortChangeKind>, Error> {
        let Some(sc) = self.sc_port().filter(|_| self.sc_takes_changes()) else {
            return Ok(None);
        };
        Ok(match (property, value) {
            (P::SC_DIRECT_CONNECT_INITIATE_ENABLE, _) if sc.settings.direct_initiate => {
                Some(ScPortChangeKind::DirectInitiate)
            }
            (P::SC_DIRECT_CONNECT_ACCEPT_ENABLE, _) if sc.settings.direct_accept_uris.is_some() => {
                Some(ScPortChangeKind::DirectAccept)
            }
            (P::COMMAND, PropertyValue::Enumerated(command)) => Some(ScPortChangeKind::Command(
                NetworkPortCommand::from_raw(*command),
            )),
            (P::COMMAND, _) => return Err(common::invalid_data_type_error()),
            _ => None,
        })
    }

    /// Whether a server holds this BACnet/SC port now: the lease it was
    /// given is still alive.
    pub(crate) fn sc_owned(&self) -> bool {
        (self.sc_port()).is_some_and(|sc| sc.changes.owner.strong_count() > 0)
    }

    #[cfg(test)]
    pub(crate) fn set_sc_generation_for_tests(&mut self, generation: u64) {
        if let Some(sc) = self.sc.as_deref_mut() {
            sc.changes.generation = generation;
        }
    }

    /// A BACnet/SC port's change generation now, whether or not values
    /// wait on it.
    pub(crate) fn sc_generation(&self) -> Option<u64> {
        Some(self.sc_port()?.changes.generation)
    }

    /// Give the port to `owner`, which says whether it answers
    /// ReinitializeDevice. The database gives a port only while no lease
    /// for it is alive.
    pub(crate) fn own_sc_internal(&mut self, owner: &Arc<()>, activation: bool) {
        if let Some(sc) = self.sc.as_deref_mut() {
            sc.changes.owner = Arc::downgrade(owner);
            sc.changes.activation = activation;
        }
    }

    /// Make the change `change` allows, a write of `value` to `property`,
    /// at `now`. Refused, changing nothing, unless the token is this
    /// port's owner's and names this port and exactly this change.
    pub(crate) fn apply_sc_change(
        &mut self,
        change: ScPortChange<'_>,
        property: P,
        value: &PropertyValue,
        now: Option<(Date, Time)>,
    ) -> Result<(), Error> {
        let named = change.port == self.oid
            && matches!(self.sc_change_kind(property, value), Ok(Some(kind)) if kind == change.kind)
            && (self.sc_port()).is_some_and(|sc| sc.owned_by(change.owner));
        let Some(sc) = self.sc.as_deref_mut().filter(|_| named) else {
            return Err(refused());
        };
        let enable = |value: &PropertyValue| match value {
            PropertyValue::Boolean(enable) => Ok(*enable),
            _ => Err(common::invalid_data_type_error()),
        };
        let state = &mut sc.changes;
        let moved_on = state.moved_on()?;
        match change.kind {
            ScPortChangeKind::DirectInitiate => {
                let enable = enable(value)?;
                // The value in effect written back leaves nothing waiting.
                state.pending.direct_initiate = (enable == state.initiate_off).then_some(enable);
            }
            ScPortChangeKind::DirectAccept => {
                let enable = enable(value)?;
                state.pending.direct_accept = (enable == state.accept_off).then_some(enable);
            }
            ScPortChangeKind::Command(NetworkPortCommand::VALIDATE_CHANGES) => {
                let verdict = match &sc.status {
                    Some(status) => status.check(&state.pending),
                    None => Err(ScPortRefusal::not_changeable()),
                };
                state.validation = Some(BACnetHealth {
                    timestamp: now.unwrap_or(UNSPECIFIED_DATE_TIME),
                    result: verdict.as_ref().map_or_else(
                        |refusal| refusal.error,
                        |()| (ErrorClass::OBJECT, ErrorCode::SUCCESS),
                    ),
                    property: verdict.as_ref().err().and_then(|refusal| refusal.property),
                    details: (verdict.err()).map(|refusal| refusal.details.into_owned()),
                });
                // Validation changes nothing that waits.
                return Ok(());
            }
            // IDLE is what the property reads, not a command; the others
            // are another network type's (Clause 12.56.14).
            ScPortChangeKind::Command(
                NetworkPortCommand::IDLE
                | NetworkPortCommand::RENEW_FD_REGISTRATION
                | NetworkPortCommand::RESTART_SUBORDINATE_DISCOVERY
                | NetworkPortCommand::RENEW_DHCP
                | NetworkPortCommand::DISCONNECT,
            ) => return Err(common::value_out_of_range_error()),
            ScPortChangeKind::Command(_) => {
                return Err(common::protocol_error(
                    ErrorClass::PROPERTY,
                    ErrorCode::OPTIONAL_FUNCTIONALITY_NOT_SUPPORTED,
                ));
            }
            // No row: an activation goes through `activate_sc_changes`.
            ScPortChangeKind::Activate => return Err(refused()),
        }
        state.generation = moved_on;
        Ok(())
    }

    /// A copy of the values waiting on a BACnet/SC port, with the change
    /// generation they were copied at; `None` when nothing waits.
    pub(crate) fn sc_pending(&self) -> Option<ScPortPending> {
        let sc = self.sc_port().filter(|sc| !sc.changes.pending.is_empty())?;
        let pending = &sc.changes.pending;
        let kinds = [
            (pending.direct_initiate).map(|_| ScPortChangeKind::DirectInitiate),
            (pending.direct_accept).map(|_| ScPortChangeKind::DirectAccept),
        ];
        Some(ScPortPending {
            port: self.oid,
            generation: sc.changes.generation,
            kinds: kinds.into_iter().flatten().collect(),
            changes: pending.clone(),
            status: sc.status.clone(),
        })
    }

    /// Put the waiting values into effect through the link, all or none,
    /// for a token that is this port's owner's, names this port's
    /// activation, and was decided for `generation`. A generation that has
    /// moved, or a token for anything else, is refused with SERVICES /
    /// SERVICE_REQUEST_DENIED: nobody decided on what waits now. A link
    /// that refuses the values leaves them waiting, and is answered as a
    /// B/IP port's refusal is, PROPERTY / INVALID_CONFIGURATION_DATA
    /// (Clause 16.4.1.3.1).
    pub(crate) fn activate_sc_changes(
        &mut self,
        change: ScPortChange<'_>,
        generation: u64,
    ) -> Result<(), Error> {
        let oid = self.oid;
        let decided = |sc: &ScPort| {
            change.port == oid
                && change.kind == ScPortChangeKind::Activate
                && sc.owned_by(change.owner)
                && sc.changes.generation == generation
        };
        let Some(sc) = self.sc.as_deref_mut().filter(|sc| decided(sc)) else {
            return Err(common::protocol_error(
                ErrorClass::SERVICES,
                ErrorCode::SERVICE_REQUEST_DENIED,
            ));
        };
        let state = &mut sc.changes;
        if state.pending.is_empty() {
            return Ok(());
        }
        let moved_on = state.moved_on()?;
        let taken = match &sc.status {
            Some(status) => status.activate(&state.pending),
            None => Err(ScPortRefusal::not_changeable()),
        };
        if let Err(refusal) = taken {
            log_debug!(object = %oid, details = %refusal.details, "BACnet/SC port activation refused");
            return Err(common::protocol_error(
                ErrorClass::PROPERTY,
                ErrorCode::INVALID_CONFIGURATION_DATA,
            ));
        }
        if let Some(enable) = state.pending.direct_initiate {
            state.initiate_off = !enable;
        }
        if let Some(enable) = state.pending.direct_accept {
            state.accept_off = !enable;
        }
        state.pending = ScPortChanges::default();
        state.generation = moved_on;
        Ok(())
    }
}
