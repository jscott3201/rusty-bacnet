//! A BACnet/SC port at its server's start (#2852, design note §6.6): what
//! a change left in the port's storage is put in force before the port is
//! served, and without one, what its link was built with.
//!
//! The start copies each port ([`ScPortAtStart`], under the database's
//! guard or while the database is the start's own). With no guard held,
//! it loads the port's storage and puts it over the configuration, part by
//! part ([`ScPortInForce`], whose rules are the ones a link opened by an
//! application is given before its first dial): the certificates and the
//! direct-connect settings each win only where a change put them there
//! ([`ScPortOrigin`]).
//! A record with no such part counts as nothing stored. With one to run,
//! the whole set is checked and built on by the link
//! ([`ScPortAtStart::restore`]): the TLS library's start verdict, by the
//! system clock, so a certificate that has only expired since still runs,
//! and anything else refuses the start. Stored certificates it refuses are
//! never replaced by those the link was built with. Then, holding the
//! database again, it puts the set in force with a token of its own
//! ([`ScPortChangeKind::Start`]): the link's swap first, then the copy in
//! effect, each direct-connect setting, the certificate Files and the
//! signing request's, all or none
//! ([`ScPortStartup::start_sc_port`]).
//!
//! [`ScPortStartup::start_sc_port`]: crate::host::ScPortStartup::start_sc_port

use alloc::sync::Arc;

use bacnet_types::enums::{ErrorClass, ErrorCode, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, Time};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{
    ScPortBeforeDial, ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal,
    ScPortRestore, ScPortSettings, ScPortStatus, ScPortSwap,
};

use super::{
    NetworkPortObject, ScPortChange, ScPortChangeKind, ScPortOrigin, ScPortProfile, ScPortSnapshot,
};
use crate::common;
use crate::prelude::*;
use crate::traits::BACnetObject;

/// A BACnet/SC port as its server's start found it, to load its storage
/// for, check and probe with no database guard held.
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
    /// The port's declaration: whether it lends a hub
    /// ([`ScPortProfile::lends_hub`]), whose port runs the certificates its
    /// link was built with, and only its direct-connect settings can come
    /// from storage (design note §6.6).
    pub profile: ScPortProfile,
    status: Option<Arc<dyn ScPortStatus>>,
    settings: ScPortSettings,
}

/// What a BACnet/SC port runs from its link's first connection, and what
/// its storage is to hold then: the port's stored record put over what its
/// link was built with (design note §6.6; Decision (lead, 2026-12-16)).
///
/// **The rules.** A record ([`ScPortSnapshot`]) holds two parts, the three
/// certificates and the two direct-connect settings, and says who put each
/// one there ([`ScPortOrigin`]). A part an activation stored
/// ([`Changed`](ScPortOrigin::Changed)) runs, and goes on running at every
/// start until the storage is cleared. A part a start saved of its
/// configuration ([`Configured`](ScPortOrigin::Configured)) gives way to
/// the configuration as it is now, so a CA taken out of the configuration
/// is no longer trusted at the next start. A port that lends its hub runs
/// the certificates its link was built with whatever is stored (the hub's
/// TLS configuration is the application's), takes the settings only where
/// an activation stored them, and its storage goes on keeping certificates
/// a change put there. A setting stored on for a function the link was not
/// built for is refused: it would be taken and then do nothing.
///
/// **One call before the first dial** ([`before_dial`](Self::before_dial)):
/// the server's SC builder, an endpoint's node and Python's node make it
/// themselves. An application that opens and dials its own BACnet/SC link,
/// and hands it to a server that keeps the port's storage, makes it before
/// that link's first connection, or the server's start refuses the stored
/// set: by then the link has connected under what it was built with.
///
/// ```
/// use bacnet_objects::network_port::{ScPortInForce, ScPortPersistence, ScPortProfile};
/// use bacnet_types::error::Error;
/// use bacnet_types::primitives::ObjectIdentifier;
/// use bacnet_types::sc_port::{ScPortBeforeDial, ScPortRefusal};
///
/// /// Why the link may not dial: its port's storage failed, or what the
/// /// storage holds can't run on it, the refusal saying why.
/// enum NotDialed {
///     Storage(Error),
///     Refused(ScPortRefusal),
/// }
///
/// /// `link` is the port's TLS configuration as the link will start
/// /// (`ScPortTls::before_dial` in `bacnet-transport`), before anything
/// /// has connected through it; `profile` the declaration its Network Port
/// /// is built with.
/// fn before_first_dial(
///     storage: &dyn ScPortPersistence,
///     port: ObjectIdentifier,
///     profile: &ScPortProfile,
///     link: &dyn ScPortBeforeDial,
/// ) -> Result<Option<ScPortRefusal>, NotDialed> {
///     let stored = storage.load(port).map_err(NotDialed::Storage)?;
///     let in_force =
///         ScPortInForce::before_dial(stored, link, profile).map_err(NotDialed::Refused)?;
///     // Only what a change stored is put in force; without one the link
///     // runs what it was built with. An operational certificate whose only
///     // fault is its date runs, and its refusal comes back to report.
///     let expired = match in_force.to_dial() {
///         Some(set) => link.restore_stored(&set).map_err(NotDialed::Refused)?,
///         None => None,
///     };
///     // A server holding the port saves this at its start too.
///     let saved = storage.save(port, &in_force.record());
///     saved.map_err(|error| NotDialed::Storage(error.into()))?;
///     Ok(expired)
/// }
/// ```
///
/// It decides from the two marks and from the link alone. It reads no
/// certificate: those it puts in force are judged by the link (its TLS
/// library's start verdict, [`ScPortBeforeDial::restore_stored`]), and those
/// it leaves out, a configuration's that gave way, are not looked at. A
/// server's start refuses a record whose unused certificates aren't
/// certificates at all, as storage that gives back what it was not given;
/// an application that wants the same asks its TLS library before this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScPortInForce {
    /// What the port runs, each part with who gave it.
    pub(crate) running: ScPortSnapshot,
    /// The certificates a change put in storage that the port doesn't run,
    /// since it lends its hub: its storage goes on keeping them.
    pub(crate) kept: Option<ScPortCertificatePems>,
}

impl ScPortInForce {
    /// What a BACnet/SC port runs from the first connection of `link`, its
    /// link before the first dial, with `stored` in its storage (`None`:
    /// nothing stored), and what that storage is to hold: see the type's
    /// rules. `profile` is the port's declaration, as its Network Port is
    /// built with: whether it lends a hub ([`ScPortProfile::lends_hub`])
    /// comes from it.
    ///
    /// # Errors
    ///
    /// The link's own refusal ([`ScPortBeforeDial::certificates`]) where its
    /// certificates are to run and it names none that fit the port's Files;
    /// and PROPERTY / INVALID_CONFIGURATION_DATA, naming the row, for a
    /// direct-connect setting stored on for a function the link was not
    /// built for.
    pub fn before_dial(
        stored: Option<ScPortSnapshot>,
        link: &dyn ScPortBeforeDial,
        profile: &ScPortProfile,
    ) -> Result<Self, ScPortRefusal> {
        let built = built_enables(&link.settings());
        Self::over(stored, link.certificates(), built, profile.lends_hub())
    }

    /// What to put in force on the link before its first dial
    /// ([`ScPortBeforeDial::restore_stored`]): the set it runs, every value
    /// given. `None` when it runs nothing a change stored: the link then
    /// runs what it was built with, and nothing is to be asked of it.
    pub fn to_dial(&self) -> Option<ScPortChanges> {
        if !self.runs_a_change() {
            return None;
        }
        let mut changes = ScPortChanges::default();
        changes.direct_initiate = Some(self.running.direct_initiate);
        changes.direct_accept = Some(self.running.direct_accept);
        changes.certificates = Some(self.certificates());
        Some(changes)
    }

    /// What the port's storage is to hold: what it runs, each part with
    /// its mark, but for a port that lends its hub, whose storage keeps the
    /// certificates a change stored in place of those it runs.
    pub fn record(&self) -> ScPortSnapshot {
        self.running.clone().keeping(self.kept.as_ref())
    }

    /// The certificates the port runs.
    pub fn certificates(&self) -> ScPortCertificatePems {
        self.running.certificates()
    }

    /// Direct initiate and direct accept as the port runs them.
    pub fn direct_connect(&self) -> [bool; 2] {
        [self.running.direct_initiate, self.running.direct_accept]
    }

    /// Whether the port runs anything a change stored: without, it runs
    /// what its link was built with.
    pub fn runs_a_change(&self) -> bool {
        [
            self.running.certificates_origin,
            self.running.settings_origin,
        ]
        .contains(&ScPortOrigin::Changed)
    }

    /// The certificates a change stored that the port doesn't run, since
    /// it lends its hub; its storage goes on keeping them.
    pub fn kept(&self) -> Option<&ScPortCertificatePems> {
        self.kept.as_ref()
    }

    /// What the link was built with, nothing a change stored: its
    /// `certificates`, and direct initiate and direct accept each on where
    /// it was `built` for them.
    pub(crate) fn configured(certificates: ScPortCertificatePems, built: [bool; 2]) -> Self {
        let [initiate, accept] = built;
        Self {
            running: ScPortSnapshot::new(
                ScPortOrigin::Configured,
                certificates.operational,
                certificates.issuers,
                ScPortOrigin::Configured,
                initiate,
                accept,
            ),
            kept: None,
        }
    }

    /// The rules of [`before_dial`](Self::before_dial), the one place they
    /// are, for every path a start takes: `stored` over what the link was
    /// built with, its `link` certificates and the functions it was `built`
    /// for. A part a change put there runs as stored, and one the
    /// configuration gave follows the configuration. A port that
    /// `lends_hub` runs the link's certificates whatever is stored, and
    /// keeps stored ones a change put there. Refused as the link refuses
    /// when its certificates are to run and it names none, and then when a
    /// setting is on for a function the link was not built for.
    pub(crate) fn over(
        stored: Option<ScPortSnapshot>,
        link: Result<ScPortCertificatePems, ScPortRefusal>,
        built: [bool; 2],
        lends_hub: bool,
    ) -> Result<Self, ScPortRefusal> {
        let changed = |origin| origin == ScPortOrigin::Changed;
        let certificates = (stored.as_ref()).filter(|stored| changed(stored.certificates_origin));
        let mut in_force = match certificates {
            Some(stored) if !lends_hub => {
                let mut in_force = Self::configured(stored.certificates(), built);
                in_force.running.certificates_origin = ScPortOrigin::Changed;
                in_force
            }
            _ => Self::configured(link?, built),
        };
        if lends_hub {
            in_force.kept = certificates.map(ScPortSnapshot::certificates);
        }
        if let Some(stored) = stored.filter(|stored| changed(stored.settings_origin)) {
            in_force.running.settings_origin = ScPortOrigin::Changed;
            in_force.running.direct_initiate = stored.direct_initiate;
            in_force.running.direct_accept = stored.direct_accept;
        }
        in_force.check_built(built)?;
        Ok(in_force)
    }

    /// Refuse a direct-connect setting on for a function the link was not
    /// `built` for: it would be taken and then do nothing (§6.6). Only one
    /// a change stored can be, since the configuration's follow `built`.
    fn check_built(&self, built: [bool; 2]) -> Result<(), ScPortRefusal> {
        let unbuilt = [
            (
                P::SC_DIRECT_CONNECT_INITIATE_ENABLE,
                "stored on, but the link was not built to initiate direct connections",
            ),
            (
                P::SC_DIRECT_CONNECT_ACCEPT_ENABLE,
                "stored on, but the link was not built to accept direct connections",
            ),
        ];
        let on = self.direct_connect();
        for ((on, built), (property, why)) in on.into_iter().zip(built).zip(unbuilt) {
            if on && !built {
                let error = (ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA);
                return Err(ScPortRefusal::new(error, why).with_property(property));
            }
        }
        Ok(())
    }
}

/// Direct initiate and direct accept as a link that starts with `settings`
/// was built for them.
pub(crate) fn built_enables(settings: &ScPortSettings) -> [bool; 2] {
    [
        settings.direct_initiate,
        settings.direct_accept_uris.is_some(),
    ]
}

/// Refuse a device claiming `claimed` on a BACnet/SC link with no BACnet/SC
/// port `held`: from protocol revision 24 the link's certificates are
/// changed through that object, and without it nothing could change them.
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
    pub fn configured(&self) -> Option<ScPortInForce> {
        let certificates = self.link_certificates().ok()?;
        Some(ScPortInForce::configured(
            certificates,
            self.built_enables(),
        ))
    }

    /// What the port runs with `stored` in its storage, and what that
    /// storage goes on keeping, by the rules of
    /// [`ScPortInForce::before_dial`] on the link the port was lent;
    /// refused as those refuse, and as by a port lent no link where the
    /// link's certificates are to run.
    pub fn over(&self, stored: ScPortSnapshot) -> Result<ScPortInForce, ScPortRefusal> {
        let link = self.link_certificates();
        let lends_hub = self.profile.lends_hub();
        ScPortInForce::over(Some(stored), link, self.built_enables(), lends_hub)
    }

    /// Have the link build what would run `in_force` from the start
    /// ([`ScPortStatus::restore`]), with no guard held: `None` when it runs
    /// nothing a change stored, and nothing is asked. Refused for a port
    /// lent no link.
    pub fn restore(
        &self,
        in_force: &ScPortInForce,
    ) -> Result<Option<ScPortRestore>, ScPortRefusal> {
        let Some(changes) = in_force.to_dial() else {
            return Ok(None);
        };
        self.lent_link()?.restore(&changes).map(Some)
    }

    /// Direct initiate and direct accept as the link was built for them,
    /// to compare with what storage holds.
    pub fn built_enables(&self) -> [bool; 2] {
        built_enables(&self.settings)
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
        Self::builtin(object).filter(|port| port.is_sc())
    }

    /// `object` as the built-in Network Port it is, if it is one.
    pub(crate) fn builtin<'a>(object: &'a (dyn BACnetObject + 'static)) -> Option<&'a Self> {
        object
            .as_stored_any(crate::traits::ObjectStorageAccess(()))
            .downcast_ref::<Self>()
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
            profile: sc.profile.clone(),
            status: sc.status.clone(),
            settings: sc.settings.clone(),
        })
    }

    /// Put `in_force` in force for `change`, a token of this port's owner
    /// that names this port's start: make `swap`, what the link built to
    /// run it, then take what it runs as the values in effect (`expired` is
    /// the start's refusal of a date alone, shown at `now`). Anything else
    /// is refused with PROPERTY / WRITE_ACCESS_DENIED, and a link that
    /// refuses the swap with PROPERTY / INVALID_CONFIGURATION_DATA; either
    /// way nothing changed. The work on the link's connections comes back.
    pub(crate) fn start_sc(
        &mut self,
        change: ScPortChange<'_>,
        in_force: &ScPortInForce,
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
        sc.changes.started(in_force, expired, now);
        Ok(reconnect)
    }
}
