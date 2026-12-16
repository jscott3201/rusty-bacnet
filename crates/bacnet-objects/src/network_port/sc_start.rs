//! A BACnet/SC port at its server's start (#2852, design note §6.6): what
//! a change left in the port's storage is put in force before the port is
//! served, and without one, what its link was built with.
//!
//! The start copies each port ([`ScPortAtStart`], under the database's
//! guard or while the database is the start's own). With no guard held,
//! it loads the port's storage. A record a start saved of the
//! configuration counts as nothing stored ([`ScPortOrigin`]). One an
//! activation saved is checked and built on by the link
//! ([`ScPortAtStart::restore`]): the TLS library's start verdict, by the
//! system clock, so a certificate that has only expired since still runs,
//! and anything else refuses the start. It never falls back to the
//! certificates the link was built with. Then, holding the database again,
//! it puts the set in force with a token of its own
//! ([`ScPortChangeKind::Start`]): the link's swap first, then the copy in
//! effect, each direct-connect setting, the certificate Files and the
//! signing request's, all or none
//! ([`ObjectDatabase::start_sc_port_internal`]).
//!
//! [`ObjectDatabase::start_sc_port_internal`]: crate::database::ObjectDatabase::start_sc_port_internal

use alloc::sync::Arc;

use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal, ScPortRestore,
    ScPortSettings, ScPortStatus, ScPortSwap,
};

use super::{NetworkPortObject, ScPortChange, ScPortChangeKind, ScPortOrigin, ScPortSnapshot};
use crate::common;
use crate::prelude::*;
use crate::traits::BACnetObject;

/// A BACnet/SC port as its server's start found it, to load its storage
/// for, check and probe with no database guard held.
#[doc(hidden)]
pub struct ScPortAtStart {
    /// The port.
    pub port: ObjectIdentifier,
    /// The Protocol_Revision the port's database claims: from 24 a server
    /// starts only with a port whose changes it can put into effect
    /// (design note §4.3).
    pub claimed: ProtocolRevision,
    /// Whether the port would take changes once a server that activates
    /// them holds it: it serves its SC rows (claim 24 and later), no other
    /// port shares its link, and its link can change.
    pub takes_changes: bool,
    /// Whether another port of the database was lent the same link view:
    /// one link runs one set, so a set stored for such a port can't be
    /// put in force.
    pub shares_link: bool,
    /// Whether the port's declaration lends a hub. Such a port takes only
    /// the direct-connect settings from storage, and runs the
    /// certificates its link was built with (design note §6.6).
    pub lends_hub: bool,
    status: Option<Arc<dyn ScPortStatus>>,
    settings: ScPortSettings,
}

/// Refuse a device claiming `claimed` on a BACnet/SC link with no BACnet/SC
/// port `held`: from protocol revision 24 the link's certificates are
/// changed through that object, and without it nothing could change them.
#[doc(hidden)]
pub fn check_sc_link_has_port(claimed: ProtocolRevision, held: bool) -> Result<(), Error> {
    if held || claimed < ProtocolRevision::R24 {
        return Ok(());
    }
    Err(Error::invalid_config(
        "a device on a BACnet/SC link needs the link's Network Port object at protocol \
         revision 24 and later, since its certificates are changed through it: declare the \
         port in the identity or add it to the database, or claim 23",
    ))
}

impl ScPortAtStart {
    /// `object`, one a database claiming `claimed` is to hold, as a start
    /// finds it before the link's first dial, when no database holds it
    /// yet; `None` when it is no BACnet/SC port. It was told no claim and
    /// lent no link, so it reads as taking no changes.
    pub fn of(object: &(dyn BACnetObject + 'static), claimed: ProtocolRevision) -> Option<Self> {
        NetworkPortObject::builtin_sc(object)?.sc_at_start(claimed)
    }

    /// What the port runs on while its storage holds no change: the
    /// certificates its link names ([`ScPortStatus::certificates`]), and
    /// each direct-connect setting on where the link was built for it,
    /// marked as the configuration's. `None` when the link names no
    /// certificates.
    pub fn configured(&self) -> Option<ScPortSnapshot> {
        let certificates = self.link_certificates().ok()?;
        let [initiate, accept] = self.built_enables();
        Some(ScPortSnapshot::new(
            ScPortOrigin::Configured,
            certificates.operational,
            certificates.issuers,
            initiate,
            accept,
        ))
    }

    /// Check `stored`, what the port's storage holds, and have the link
    /// build what would run it ([`ScPortStatus::restore`]), with no guard
    /// held. An enable stored on for a function the link was not built
    /// for is refused first: it would be taken and then do nothing (§6.6).
    /// So is a port lent no link. A port that lends a hub asks with the
    /// certificates its link names in place of the stored ones
    /// ([`Self::lends_hub`]), and is refused when the link names none.
    pub fn restore(&self, stored: &ScPortSnapshot) -> Result<ScPortRestore, ScPortRefusal> {
        let unbuilt = |property, function: &'static str| {
            let error = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
            Err(ScPortRefusal::new(error, function).with_property(property))
        };
        if stored.direct_initiate && !self.settings.direct_initiate {
            return unbuilt(
                P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
                "stored on, but the link was not built to initiate direct connections",
            );
        }
        if stored.direct_accept && self.settings.direct_accept_uris.is_none() {
            return unbuilt(
                P::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
                "stored on, but the link was not built to accept direct connections",
            );
        }
        let Some(status) = &self.status else {
            return Err(ScPortRefusal::not_changeable());
        };
        let mut changes = ScPortChanges::default();
        changes.direct_initiate = Some(stored.direct_initiate);
        changes.direct_accept = Some(stored.direct_accept);
        changes.certificates = match self.lends_hub {
            true => Some(status.certificates()?),
            false => Some(ScPortCertificatePems::new(
                stored.operational_certificate.clone(),
                stored.issuer_certificates.clone(),
            )),
        };
        status.restore(&changes)
    }

    /// Direct initiate and direct accept as the link was built for them,
    /// to compare with what storage holds.
    pub fn built_enables(&self) -> [bool; 2] {
        [
            self.settings.direct_initiate,
            self.settings.direct_accept_uris.is_some(),
        ]
    }

    /// The certificates the port's link names, to compare with what
    /// storage holds; refused, saying why, when it names none that fit the
    /// port's Files.
    pub fn link_certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        self.lent_link()?.certificates()
    }

    /// The signing request for the key the port's link runs on
    /// ([`ScPortStatus::signing_request`]), with no guard held.
    pub fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        self.lent_link()?.signing_request()
    }

    /// The settings the port's link started with, their defaults for a port
    /// lent no link.
    pub fn settings(&self) -> &ScPortSettings {
        &self.settings
    }

    /// Whether the port was lent a link: one a device on another link
    /// declares is not.
    pub fn has_link(&self) -> bool {
        self.status.is_some()
    }

    /// The link the port was lent, or the refusal of a port lent none.
    fn lent_link(&self) -> Result<&dyn ScPortStatus, ScPortRefusal> {
        (self.status.as_deref()).ok_or_else(ScPortRefusal::not_changeable)
    }
}

impl core::fmt::Debug for ScPortAtStart {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScPortAtStart")
            .field("port", &self.port)
            .field("takes_changes", &self.takes_changes)
            .finish_non_exhaustive()
    }
}

impl NetworkPortObject {
    /// `object` as the built-in BACnet/SC port it is, if it is one.
    pub(crate) fn builtin_sc<'a>(object: &'a (dyn BACnetObject + 'static)) -> Option<&'a Self> {
        object
            .as_stored_any(crate::traits::ObjectStorageAccess(()))
            .downcast_ref::<Self>()
            .filter(|port| port.is_sc_internal())
    }

    /// This BACnet/SC port as a start finds it in a database claiming
    /// `claimed`; `None` for another port. A port a wrapper keeps from
    /// hearing that claim takes no changes.
    pub(crate) fn sc_at_start(&self, claimed: ProtocolRevision) -> Option<ScPortAtStart> {
        let sc = self.sc_port()?;
        Some(ScPortAtStart {
            port: self.oid,
            claimed,
            takes_changes: self.claimed >= ProtocolRevision::R24 && sc.could_take_changes(),
            shares_link: sc.shares_link(),
            lends_hub: sc.profile.hub_function.is_some(),
            status: sc.status.clone(),
            settings: sc.settings.clone(),
        })
    }

    /// Put `stored` in force for `change`, a token of this port's owner
    /// that names this port's start: make `swap`, what the link built to
    /// run it, then take `stored` as the values in effect (`expired` is
    /// the start's refusal of a date alone, shown at `now`). Anything else
    /// is refused with PROPERTY / WRITE_ACCESS_DENIED, and a link that
    /// refuses the swap with PROPERTY / INVALID_CONFIGURATION_DATA; either
    /// way nothing changed. The work on the link's connections comes back.
    pub(crate) fn start_sc(
        &mut self,
        change: ScPortChange<'_>,
        stored: &ScPortSnapshot,
        swap: Option<Box<dyn ScPortSwap>>,
        expired: Option<&ScPortRefusal>,
        now: Option<(Date, Time)>,
    ) -> Result<ScPortReconnect, Error> {
        let oid = self.oid;
        let named = |sc: &super::sc::ScPort| {
            change.port() == oid
                && change.kind() == ScPortChangeKind::Start
                && sc.owned_by(change.owner())
        };
        let Some(sc) = self.sc.as_deref_mut().filter(|sc| named(sc)) else {
            return Err(common::write_access_denied_error());
        };
        let reconnect = match swap.map(|swap| swap.swap()) {
            None => ScPortReconnect::none(),
            Some(Ok(reconnect)) => reconnect,
            Some(Err(_)) => {
                return Err(common::protocol_error(
                    ErrorClass::PROPERTY,
                    ErrorCode::INVALID_CONFIGURATION_DATA,
                ));
            }
        };
        sc.changes.started(stored, expired, now);
        Ok(reconnect)
    }
}
