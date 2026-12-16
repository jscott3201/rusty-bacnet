//! What a BACnet/SC port needs before its device may claim protocol
//! revision 24 or later (#2852, design note §4.3): from there on a peer
//! changes the port's certificates and settings over the network, so a
//! server that could not take such a change, keep it or put it into effect
//! is refused at its start, each missing piece in its own words.
//!
//! Three checks, each made twice by the one caller that has what it asks
//! for: before the link's first dial
//! ([`restore_before_dial`](super::sc_port_start::restore_before_dial)), so
//! nothing connects for a claim that can't stand, and at every start on the
//! running link ([`prepare`](super::sc_port_start::prepare)), which a link
//! the application dialled itself reaches first.
//!
//! - [`check_settings`], what the server and the link were given: storage
//!   (Decision (maintainer, 2026-12-07): "Require storage for 24"), a
//!   ReinitializeDevice handler, a link that reconnects and that no other
//!   port shares, and timers of whole seconds.
//! - [`check_material`], on the certificates that will run, a stored set's
//!   once it is in force: one operational certificate and at most two
//!   issuers, and a key the signing request can be signed with.
//! - The save the start probes the storage with
//!   ([`probe`](super::sc_port_start)), on storage that can never make one
//!   durable (Decision (maintainer, 2026-12-16)). A save that fails in any
//!   other way refuses nothing: the port is read-only.
//!
//! Below revision 24 none refuses anything.

use bacnet_objects::network_port::ScPortAtStart;
use bacnet_types::error::{Error, Refusal};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortRefusal, ScPortSettings};

use super::ServerConfig;
use super::sc_port_start::described;

/// Whether `port` claims a revision that has peers change it.
pub(super) fn applies(port: &ScPortAtStart) -> bool {
    port.claimed >= ProtocolRevision::R24
}

/// Refuse `port`'s claim for what its server, `config`, or its link, which
/// runs with `settings`, was not given. `shared`: another port runs on the
/// same link.
pub(super) fn check_settings(
    port: &ScPortAtStart,
    shared: bool,
    config: &ServerConfig,
    settings: &ScPortSettings,
) -> Result<(), Error> {
    if !applies(port) {
        return Ok(());
    }
    let why = if config.sc_port_persistence.is_none() {
        "the server has no storage for the port's certificates, and one a peer activates has \
         to outlive a restart"
    } else if config.on_reinitialize.is_none() {
        "the server has no ReinitializeDevice handler, and that request is what puts a peer's \
         changes into effect"
    } else if shared {
        "another BACnet/SC port shares its link, and one link can't take the changes of two"
    } else if !settings.reconnects {
        "its link does not reconnect, and an activated change runs on the connection made \
         after it: it needs a reconnect policy that allows at least one round"
    } else {
        return settings
            .check_whole_seconds()
            .map_err(|refusal| refused(port, &described(&refusal)));
    };
    Err(refused(port, why))
}

/// Refuse `port`'s claim for what its link runs on: `certificates` that
/// don't fit the port's Files, or a key no `request` can be signed with.
/// Gives the request, for the port's signing request File.
pub(super) fn check_material(
    port: &ScPortAtStart,
    certificates: Result<ScPortCertificatePems, ScPortRefusal>,
    request: impl FnOnce() -> Result<Vec<u8>, ScPortRefusal>,
) -> Result<Vec<u8>, Error> {
    if !applies(port) {
        return Ok(Vec::new());
    }
    let refusal = match certificates.and_then(|_| request()) {
        Ok(request) => return Ok(request),
        Err(refusal) => refusal,
    };
    Err(refused(port, &described(&refusal)))
}

/// The refusal of `port`'s claim, saying why and what still works.
pub(super) fn refused(port: &ScPortAtStart, why: &str) -> Error {
    Error::InvalidConfig(Refusal::text(format!(
        "BACnet/SC port {} can't claim protocol revision {}: {why}; a device may claim \
         revision 23 without it",
        port.port.instance_number(),
        port.claimed.get()
    )))
}
