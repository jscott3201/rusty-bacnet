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
//! ([`own_sc_ports`](crate::host::ScPortChangeSteps::own_sc_ports))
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
//! port's change generation on. An activation carries what the link
//! prepared from a copy of what waits ([`ScPortPrepared`]), for the
//! generation its decision was made for, and is refused when the counter
//! has moved or what waits is not what was prepared, so what goes into
//! effect is exactly what was checked and allowed.
//! [`activate_network_port_changes`](crate::database::ObjectDatabase::activate_network_port_changes)
//! leaves these values waiting: they go into effect only through
//! [`activate_sc_port_changes`](crate::host::ScPortChangeSteps::activate_sc_port_changes).
//!
//! The rows take writes only on a port whose owner can activate them (a
//! server that answers ReinitializeDevice and keeps what it activates in
//! storage) and whose link can change ([`ScPortStatus::can_change`]); on
//! any other they stay read-only, since a written value could never take
//! effect, or not last past a restart.
//!
//! **One port a link.** A port takes no change of any kind (the enables,
//! Command, its certificate Files) while another port of the database was
//! lent the same link view. Each port keeps its own waiting values, copy
//! in effect and generation, and one link can run on one set only: two
//! ports could otherwise activate different sets on it, or one could
//! report a certificate in effect that the other had replaced. Such ports
//! stay read-only, and the publication's log says why. Activating one set
//! for every port of a link is a later design.
//!
//! **Certificates.** A write to the operational certificate File or an
//! issuer certificate File (Clauses 12.56.Y24 and Y25) carries a token
//! too, of that File's kind for the port that names it
//! ([`apply_sc_certificate_write`](crate::host::ScCertificateFileSteps::apply_sc_certificate_write)).
//! The File holds what was written; the port keeps the copy in effect, and
//! Changes_Pending reads TRUE while a File differs from it. A link checks
//! and activates the three as one set ([`ScPortCertificatePems`]). A port
//! whose declaration lends a hub refuses every such write, token or not:
//! the hub's TLS configuration is the application's.
//!
//! **Command** (Clause 12.56.14) is served by such a port, with
//! Command_Validation_Result (Clause 12.56.Y28). VALIDATE_CHANGES records
//! the verdict the link made on a copy of the waiting values with no guard
//! held ([`ScPortVerdict`]), for the generation the copy was made at, and
//! changes nothing else; the property reads IDLE again before the write is
//! answered.

use alloc::sync::{Arc, Weak};

use bacnet_encoding::constructed::sc_port::encode_health;
use bacnet_types::constructed::{BACnetHealth, UNSPECIFIED_DATE_TIME};
use bacnet_types::enums::{ErrorClass, ErrorCode, NetworkPortCommand, PropertyIdentifier as P};
use bacnet_types::error::Error;
use bacnet_types::primitives::{Date, ObjectIdentifier, PropertyValue, Time};
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{
    MAX_ERROR_DETAILS, ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal,
    ScPortStatus, ScPortSwap,
};
use bytes::BytesMut;

use super::sc::ScPort;
use super::{CertificateKind, NetworkPortObject, ScPortInForce, ScPortOrigin, ScPortSnapshot};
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
    /// A write to the File that holds the port's operational certificate:
    /// its data, or its File_Size.
    OperationalCertificate,
    /// The same for the File of an issuer certificate, slot 1 or 2.
    IssuerCertificate(u8),
    /// Putting in force, as the server starts, what the port's storage
    /// holds or, with nothing stored, what its link runs on (design note
    /// §6.6). The server's own act: no peer asks for it, and no policy is
    /// asked.
    Start,
}

impl ScPortChangeKind {
    /// The kind a write to a certificate File of `kind` is; none for the
    /// signing request's, which takes no write.
    fn of_file(kind: CertificateKind) -> Option<Self> {
        match kind {
            CertificateKind::Operational => Some(Self::OperationalCertificate),
            CertificateKind::Issuer(slot) => Some(Self::IssuerCertificate(slot)),
            CertificateKind::SigningRequest => None,
        }
    }
}

/// What a write would change on a BACnet/SC port that takes the change
/// now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScPortTarget {
    /// The port: the one written, or the one that names the File written.
    pub port: ObjectIdentifier,
    /// What would change.
    pub kind: ScPortChangeKind,
    /// The port's declaration lends a hub and this is a change to a
    /// certificate, which such a port refuses whoever asks: there is
    /// nothing to decide.
    pub hub_lent: bool,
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
    /// The port the change is for.
    pub(crate) fn port(&self) -> ObjectIdentifier {
        self.port
    }

    /// What the change is.
    pub(super) fn kind(&self) -> ScPortChangeKind {
        self.kind
    }

    /// The lease the token borrows.
    pub(super) fn owner(&self) -> &'a Arc<()> {
        self.owner
    }

    /// The right to make the `kind` change to `port`, for the holder of
    /// `owner`, the lease
    /// [`own_sc_ports`](crate::host::ScPortChangeSteps::own_sc_ports)
    /// returned.
    pub fn new(owner: &'a Arc<()>, port: ObjectIdentifier, kind: ScPortChangeKind) -> Self {
        Self { owner, port, kind }
    }
}

/// A BACnet/SC port's waiting values as a first pass copies them under a
/// read guard, to decide on, check and prepare with no database guard
/// held: an activation's, or a VALIDATE_CHANGES command's.
pub struct ScPortPending {
    /// The port.
    pub port: ObjectIdentifier,
    /// The port's change generation when the copy was made.
    pub generation: u64,
    /// Which settings wait.
    pub kinds: Vec<ScPortChangeKind>,
    changes: Option<ScPortChanges>,
    status: Option<Arc<dyn ScPortStatus>>,
    /// What the port's storage is to hold once these values are in
    /// effect.
    stored: ScPortSnapshot,
}

impl ScPortPending {
    /// Have the link check the copied values, changing nothing, with no
    /// guard held: the verdict a VALIDATE_CHANGES records, for this port
    /// and this generation only.
    pub fn validate(&self) -> ScPortVerdict {
        let result = match (&self.status, &self.changes) {
            (Some(status), Some(changes)) => status.check(changes),
            _ => Err(ScPortRefusal::not_changeable()),
        };
        if let Err(refusal) = &result {
            let (object, details) = (self.port, logged(&refusal.details));
            log_debug!(%object, details = ?details, "BACnet/SC port validation refused");
        }
        ScPortVerdict {
            port: self.port,
            generation: self.generation,
            refusal: result.err().map(|refusal| Refusal {
                error: refusal.error,
                property: refusal.property,
                details: Details::of(&refusal.details),
            }),
        }
    }

    /// Have the link check the copied values and build what it would run
    /// on, changing nothing, with no guard held: what an activation swaps
    /// in under its guard, for this port and this generation only.
    pub fn prepare(&self) -> Result<ScPortPrepared, ScPortRefusal> {
        let (Some(status), Some(changes)) = (&self.status, &self.changes) else {
            return Err(ScPortRefusal::not_changeable());
        };
        let swap = status.prepare(changes).inspect_err(|refusal| {
            let (object, details) = (self.port, logged(&refusal.details));
            log_debug!(%object, details = ?details, "BACnet/SC port check refused");
        })?;
        // Signed here, where no guard is held, for the certificate that
        // will be in effect. A refusal stops no activation.
        let signing_request = (self.kinds)
            .contains(&ScPortChangeKind::OperationalCertificate)
            .then(|| swap.signing_request());
        Ok(ScPortPrepared {
            port: self.port,
            generation: self.generation,
            changes: changes.clone(),
            swap,
            signing_request,
        })
    }

    /// What the port's storage is to hold once the copied values are in
    /// effect: the certificates and the two direct-connect settings.
    pub fn stored(&self) -> &ScPortSnapshot {
        &self.stored
    }
}

/// A link's verdict on a copy of what waits on a BACnet/SC port, made with
/// no guard held ([`ScPortPending::validate`], the only way to one). The
/// port records it as its Command_Validation_Result only while its change
/// generation is still the copy's.
///
/// It holds nothing to drop: a request carries it beside its decisions,
/// and a string there made every WriteProperty's audit drop larger, which
/// cost 26 instructions a request in `perf-counts` (#2852).
#[derive(Clone, Copy, Debug)]
pub struct ScPortVerdict {
    port: ObjectIdentifier,
    generation: u64,
    /// The link's refusal; none when it would take the values.
    refusal: Option<Refusal>,
}

/// A link's refusal as a port records it.
#[derive(Clone, Copy, Debug)]
struct Refusal {
    error: (ErrorClass, ErrorCode),
    property: Option<P>,
    details: Details,
}

/// The most of a link's words on a refusal a debug line shows, in bytes:
/// far more than a port records ([`MAX_ERROR_DETAILS`]), and bounded all
/// the same, since the words are the link's.
const LOGGED_DETAILS: usize = 512;

/// A link's words on a refusal as a debug line shows them: cut to
/// [`LOGGED_DETAILS`] bytes at a character boundary. A line logs them
/// with `?`, so what is not printable comes out escaped.
fn logged(words: &str) -> &str {
    words
        .get(..words.floor_char_boundary(LOGGED_DETAILS))
        .unwrap_or(words)
}

/// A link's words on a refusal as a port records them: their printable
/// ASCII, cut to [`MAX_ERROR_DETAILS`] characters, as the port's
/// connection records keep a link's words, held in place.
#[derive(Clone, Copy)]
struct Details {
    text: [u8; MAX_ERROR_DETAILS],
    len: u8,
}

impl Details {
    fn of(words: &str) -> Self {
        let mut details = Self {
            text: [0; MAX_ERROR_DETAILS],
            len: 0,
        };
        let printable = (words.bytes()).filter(|byte| byte.is_ascii_graphic() || *byte == b' ');
        for (slot, byte) in details.text.iter_mut().zip(printable) {
            *slot = byte;
            details.len += 1;
        }
        details
    }

    fn as_str(&self) -> &str {
        // Printable ASCII only, so always UTF-8.
        core::str::from_utf8(&self.text[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl core::fmt::Debug for Details {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(self.as_str(), f)
    }
}

/// What a link prepared to put a copy of a BACnet/SC port's waiting values
/// into effect ([`ScPortPending::prepare`], the only way to one): the
/// values, checked and built on with no guard held, for the port and the
/// change generation they were copied at.
pub struct ScPortPrepared {
    port: ObjectIdentifier,
    generation: u64,
    changes: ScPortChanges,
    swap: Box<dyn ScPortSwap>,
    /// The signing request for the operational certificate that goes into
    /// effect, or why there is none; `None` when that certificate stays.
    signing_request: Option<Result<Vec<u8>, ScPortRefusal>>,
}

impl ScPortPrepared {
    /// Take the signing request the port's File is to hold once the values
    /// are in effect ([`ScPortSwap::signing_request`]).
    pub(crate) fn take_signing_request(&mut self) -> Option<Result<Vec<u8>, ScPortRefusal>> {
        self.signing_request.take()
    }

    /// The port.
    pub fn port(&self) -> ObjectIdentifier {
        self.port
    }

    /// The change generation the values were copied at.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl core::fmt::Debug for ScPortPrepared {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScPortPrepared")
            .field("port", &self.port)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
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
    /// Whether an activation, or the start from storage, turned direct
    /// initiate off since the port was published.
    initiate_off: bool,
    /// The same for direct accept.
    accept_off: bool,
    /// Moves on with every accepted change to what waits.
    generation: u64,
    /// The verdict of the last VALIDATE_CHANGES; none before the first.
    validation: Option<BACnetHealth>,
    /// The certificates in effect, as the Files held them when the port
    /// was published or last activated.
    activated: ScPortCertificatePems,
    /// Whether an activation gave the certificates in effect, in this run
    /// or in one before it, and not the link's configuration: what the
    /// port's storage says of them (`ScPortOrigin`).
    certificates_changed: bool,
    /// The same for the two direct-connect settings.
    settings_changed: bool,
    /// The certificates a change put in the port's storage that the port
    /// doesn't run, since its declaration lends a hub: its storage keeps
    /// them, as a change's, through everything the port saves. Such a port
    /// takes no certificate change, so nothing replaces them while it runs.
    kept: Option<ScPortCertificatePems>,
    /// Which certificate Files differ from the copy in effect: the
    /// operational certificate's, then the two issuers'.
    differs: [bool; 3],
    /// Another port of the database was lent the same link view, so this
    /// one takes no changes (see the module docs).
    shared: bool,
}

/// Where a File of `kind` is among the three certificates; none for the
/// signing request's.
fn slot(kind: CertificateKind) -> Option<usize> {
    match kind {
        CertificateKind::Operational => Some(0),
        CertificateKind::Issuer(slot @ (1 | 2)) => Some(usize::from(slot)),
        _ => None,
    }
}

impl ScChangeState {
    /// The port was published: its link runs with its own settings, and
    /// nothing written before waits any longer.
    pub(super) fn published(&mut self) {
        self.pending = ScPortChanges::default();
        self.initiate_off = false;
        self.accept_off = false;
        self.validation = None;
        self.activated = ScPortCertificatePems::default();
        self.certificates_changed = false;
        self.settings_changed = false;
        self.kept = None;
        self.differs = [false; 3];
        // At the top of the counter nothing more is accepted (`moved_on`),
        // and what waited is gone, so a decision made earlier finds
        // nothing to put into effect.
        self.generation = self.generation.saturating_add(1);
    }

    /// The server's start put `in_force` in force (`sc_start`): what it
    /// runs is the copy in effect and how each enable reads, with who gave
    /// each part, nothing waits, and the generation moves on, as at a
    /// publication. What it keeps beside that stays in what the port saves.
    /// `expired` is the start's refusal of the operational certificate's
    /// date alone, which did not stop the start: Command_Validation_Result
    /// reads it, dated `now`, until the next VALIDATE_CHANGES.
    pub(super) fn started(
        &mut self,
        in_force: &ScPortInForce,
        expired: Option<&ScPortRefusal>,
        now: Option<(Date, Time)>,
    ) {
        let running = &in_force.running;
        self.pending = ScPortChanges::default();
        self.initiate_off = !running.direct_initiate;
        self.accept_off = !running.direct_accept;
        self.validation = expired.map(|refusal| BACnetHealth {
            timestamp: now.unwrap_or(UNSPECIFIED_DATE_TIME),
            result: refusal.error,
            property: refusal.property,
            details: Some(String::from(Details::of(&refusal.details).as_str())),
        });
        self.activated = running.certificates();
        self.certificates_changed = running.certificates_origin == ScPortOrigin::Changed;
        self.settings_changed = running.settings_origin == ScPortOrigin::Changed;
        self.kept = in_force.kept.clone();
        self.differs = [false; 3];
        self.generation = self.generation.saturating_add(1);
    }

    /// The change generation after one more accepted change; a refusal at
    /// the top of the counter, where a later change could no longer be
    /// told from the one a decision was made for.
    fn moved_on(&self) -> Result<u64, Error> {
        self.generation.checked_add(1).ok_or_else(refused)
    }

    /// Whether anything waits: a written enable, or a certificate File
    /// that differs from the copy in effect.
    fn waits(&self) -> bool {
        !self.pending.is_empty() || self.differs != [false; 3]
    }

    /// The copy in effect of the certificate a File of `kind` holds.
    fn activated(&self, kind: CertificateKind) -> Option<&[u8]> {
        Some(match slot(kind)? {
            0 => &self.activated.operational,
            issuer => &self.activated.issuers[issuer - 1],
        })
    }

    /// What waits, as the link is to judge it: the written enables and,
    /// while a File differs, `files`, the three certificates as the Files
    /// hold them. `None` when a File differs and `files` was not handed
    /// over: there is then nothing a link could judge whole.
    fn waiting(&self, files: Option<ScPortCertificatePems>) -> Option<ScPortChanges> {
        let mut changes = self.pending.clone();
        if self.differs != [false; 3] {
            changes.certificates = Some(files?);
        }
        Some(changes)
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
        health_value(self.validation.as_ref())
    }
}

/// `verdict` as Command_Validation_Result reads it. Before the first
/// validation there is none, and no error was found: SUCCESS, with no time
/// (Clause 12.56.Y27 gives the fields).
pub(super) fn health_value(verdict: Option<&BACnetHealth>) -> Result<PropertyValue, Error> {
    let healthy = BACnetHealth {
        timestamp: UNSPECIFIED_DATE_TIME,
        result: (ErrorClass::OBJECT, ErrorCode::SUCCESS),
        property: None,
        details: None,
    };
    let mut buf = BytesMut::new();
    encode_health(&mut buf, verdict.unwrap_or(&healthy))?;
    Ok(PropertyValue::ApplicationData(buf.to_vec()))
}

/// Whether `changes` gives the port certificates.
fn changes_certificates(changes: &ScPortChanges) -> bool {
    changes.certificates.is_some()
}

/// Whether `changes` gives the port a direct-connect setting.
fn changes_settings(changes: &ScPortChanges) -> bool {
    changes.direct_initiate.is_some() || changes.direct_accept.is_some()
}

/// The refusal of a change that carries no token for it.
fn refused() -> Error {
    common::write_access_denied_error()
}

impl ScPort {
    /// Whether the port takes changes: its owner activates them, no
    /// other port shares its link, and the link can put them into effect.
    pub(super) fn takes_changes(&self) -> bool {
        self.changes.activation && self.could_take_changes()
    }

    /// Whether another port of the database was lent the same link view.
    pub(super) fn shares_link(&self) -> bool {
        self.changes.shared
    }

    /// Whether the port would take changes once a server that activates
    /// them holds it: no other port shares its link, and the link can put
    /// them into effect.
    pub(super) fn could_take_changes(&self) -> bool {
        !self.changes.shared
            && self
                .status
                .as_ref()
                .is_some_and(|status| status.can_change())
    }

    /// Whether `owner` is the lease this port was given.
    pub(super) fn owned_by(&self, owner: &Arc<()>) -> bool {
        (self.changes.owner.upgrade()).is_some_and(|current| Arc::ptr_eq(&current, owner))
    }

    /// What the port's storage holds for the values in effect or, with
    /// `waiting`, for those values once they are: the certificates, and
    /// each direct-connect setting as it runs, never on for a function the
    /// link was not started with. Each part is a change's once one gave it,
    /// the waiting one included. Certificates the port keeps and doesn't
    /// run stand in place of those in effect.
    fn snapshot(&self, waiting: Option<&ScPortChanges>) -> ScPortSnapshot {
        let state = &self.changes;
        let initiate =
            (waiting.and_then(|waiting| waiting.direct_initiate)).unwrap_or(!state.initiate_off);
        let accept =
            (waiting.and_then(|waiting| waiting.direct_accept)).unwrap_or(!state.accept_off);
        let certificates =
            (waiting.and_then(|waiting| waiting.certificates.as_ref())).unwrap_or(&state.activated);
        let origin = |changed: bool| match changed {
            true => ScPortOrigin::Changed,
            false => ScPortOrigin::Configured,
        };
        ScPortSnapshot::new(
            origin(state.certificates_changed || waiting.is_some_and(changes_certificates)),
            certificates.operational.clone(),
            certificates.issuers.clone(),
            origin(state.settings_changed || waiting.is_some_and(changes_settings)),
            self.settings.direct_initiate && initiate,
            self.settings.direct_accept_uris.is_some() && accept,
        )
        .keeping(state.kept.as_ref())
    }
}

impl NetworkPortObject {
    /// Whether this is a BACnet/SC port that takes changes now: it serves
    /// its SC rows, its owner activates changes and its link can change.
    /// Its certificate Files' Read_Only says so too.
    pub(crate) fn sc_takes_changes(&self) -> bool {
        self.claimed >= ProtocolRevision::R24 && self.sc_port().is_some_and(ScPort::takes_changes)
    }

    /// Whether `other` was lent the very link view this port was: the
    /// same allocation, not an equal one.
    pub(crate) fn sc_status_shared_with(&self, other: &Self) -> bool {
        let lent = |port: &Self| port.sc_port().and_then(|sc| sc.status.clone());
        matches!((lent(self), lent(other)), (Some(mine), Some(theirs)) if Arc::ptr_eq(&mine, &theirs))
    }

    /// Say whether another port of the database shares this port's link.
    pub(crate) fn set_sc_shared(&mut self, shared: bool) {
        if let Some(sc) = self.sc.as_deref_mut() {
            sc.changes.shared = shared;
        }
    }

    /// Whether values written to a BACnet/SC port wait for activation.
    pub(crate) fn sc_changes_pending(&self) -> bool {
        (self.sc_port()).is_some_and(|sc| sc.changes.waits())
    }

    /// The copy in effect of the certificate this port's File of `kind`
    /// holds; none for another port or the signing request's File.
    pub(crate) fn sc_activated_certificate(&self, kind: CertificateKind) -> Option<&[u8]> {
        self.sc_port()?.changes.activated(kind)
    }

    /// Take `pems` as the certificates in effect, as a publication's
    /// Files hold them: nothing differs.
    pub(crate) fn sc_certificates_published(&mut self, pems: ScPortCertificatePems) {
        if let Some(sc) = self.sc.as_deref_mut() {
            sc.changes.activated = pems;
            sc.changes.differs = [false; 3];
        }
    }

    /// What a write to this port's certificate File of `kind` would
    /// change, when the port takes that change now: `None` for a port
    /// that takes no changes, one that does not name `file` for that
    /// certificate, and the signing request's File.
    pub(crate) fn sc_certificate_target(
        &self,
        file: &ObjectIdentifier,
        kind: CertificateKind,
    ) -> Option<ScPortTarget> {
        let sc = self.sc_port().filter(|_| self.sc_takes_changes())?;
        let named = sc.profile.certificate_files.instances()[..3][slot(kind)?];
        if named != file.instance_number() {
            return None;
        }
        Some(ScPortTarget {
            port: self.oid,
            kind: ScPortChangeKind::of_file(kind)?,
            hub_lent: sc.profile.hub_function.is_some(),
        })
    }

    /// Whether `change` allows a write to this port's certificate File
    /// `file` of `kind` now: the token is this port's owner's and names
    /// this port and that File's kind, the port takes changes and lends
    /// no hub, and its change generation can move on. The generation an
    /// accepted write moves it to.
    pub(crate) fn sc_certificate_change(
        &self,
        change: ScPortChange<'_>,
        file: &ObjectIdentifier,
        kind: CertificateKind,
    ) -> Option<u64> {
        let target = self.sc_certificate_target(file, kind)?;
        let sc = self.sc_port()?;
        let allowed = change.port == self.oid
            && change.kind == target.kind
            && sc.owned_by(change.owner)
            && !target.hub_lent;
        sc.changes.moved_on().ok().filter(|_| allowed)
    }

    /// A write to this port's certificate File of `kind` was made:
    /// `differs` says whether the File now differs from the copy in
    /// effect, and `generation` is what
    /// [`sc_certificate_change`](Self::sc_certificate_change) gave.
    pub(crate) fn sc_certificate_written(
        &mut self,
        kind: CertificateKind,
        differs: bool,
        generation: u64,
    ) {
        if let (Some(sc), Some(slot)) = (self.sc.as_deref_mut(), slot(kind)) {
            sc.changes.differs[slot] = differs;
            sc.changes.generation = generation;
        }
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
    pub(crate) fn own_sc(&mut self, owner: &Arc<()>, activation: bool) {
        if let Some(sc) = self.sc.as_deref_mut() {
            sc.changes.owner = Arc::downgrade(owner);
            sc.changes.activation = activation;
        }
    }

    /// Make the change `change` allows, a write of `value` to `property`,
    /// at `now`. Refused, changing nothing, unless the token is this
    /// port's owner's and names this port and exactly this change.
    ///
    /// VALIDATE_CHANGES records `verdict`, which the link made on a copy
    /// of what waits with no guard held; none is refused as undecided. A
    /// verdict on another port is refused the same way, and one on a
    /// generation that has moved since (a write landed after the copy) is
    /// refused with OBJECT / BUSY, recording nothing: it is no verdict on
    /// what waits now.
    pub(crate) fn apply_sc_change(
        &mut self,
        change: ScPortChange<'_>,
        property: P,
        value: &PropertyValue,
        now: Option<(Date, Time)>,
        verdict: Option<ScPortVerdict>,
    ) -> Result<(), Error> {
        let oid = self.oid;
        let named = change.port == oid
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
                // The link's verdict was made ahead of the guard; nothing
                // here asks the link.
                let Some(verdict) = verdict.filter(|verdict| verdict.port == oid) else {
                    return Err(refused());
                };
                if verdict.generation != state.generation {
                    return Err(common::protocol_error(ErrorClass::OBJECT, ErrorCode::BUSY));
                }
                let refusal = verdict.refusal;
                state.validation = Some(BACnetHealth {
                    timestamp: now.unwrap_or(UNSPECIFIED_DATE_TIME),
                    result: refusal.map_or((ErrorClass::OBJECT, ErrorCode::SUCCESS), |refusal| {
                        refusal.error
                    }),
                    property: refusal.and_then(|refusal| refusal.property),
                    details: refusal.map(|refusal| String::from(refusal.details.as_str())),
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
            // No row: an activation goes through `activate_sc_changes`, a
            // certificate File's write through the database, and a start
            // through `start_sc`.
            ScPortChangeKind::Activate
            | ScPortChangeKind::OperationalCertificate
            | ScPortChangeKind::IssuerCertificate(_)
            | ScPortChangeKind::Start => return Err(refused()),
        }
        state.generation = moved_on;
        Ok(())
    }

    /// A copy of the values waiting on a BACnet/SC port that takes
    /// changes, with the change generation they were copied at, whether or
    /// not anything waits: what a VALIDATE_CHANGES has the link judge.
    /// `files` is what the port's certificate Files hold.
    pub(crate) fn sc_copy(&self, files: Option<ScPortCertificatePems>) -> Option<ScPortPending> {
        let sc = self.sc_port().filter(|_| self.sc_takes_changes())?;
        let state = &sc.changes;
        let differs = |slot: usize, kind| state.differs[slot].then_some(kind);
        let kinds = [
            (state.pending.direct_initiate).map(|_| ScPortChangeKind::DirectInitiate),
            (state.pending.direct_accept).map(|_| ScPortChangeKind::DirectAccept),
            differs(0, ScPortChangeKind::OperationalCertificate),
            differs(1, ScPortChangeKind::IssuerCertificate(1)),
            differs(2, ScPortChangeKind::IssuerCertificate(2)),
        ];
        let changes = state.waiting(files);
        Some(ScPortPending {
            port: self.oid,
            generation: state.generation,
            kinds: kinds.into_iter().flatten().collect(),
            stored: sc.snapshot(changes.as_ref()),
            changes,
            status: sc.status.clone(),
        })
    }

    /// [`sc_copy`](Self::sc_copy) when something waits; `None` when
    /// nothing does.
    pub(crate) fn sc_pending(&self, files: Option<ScPortCertificatePems>) -> Option<ScPortPending> {
        self.sc_port().filter(|sc| sc.changes.waits())?;
        self.sc_copy(files)
    }

    /// The certificates in effect on this port; `None` for a port that is
    /// not a BACnet/SC port.
    pub(crate) fn sc_certificates(&self) -> Option<&ScPortCertificatePems> {
        Some(&self.sc_port()?.changes.activated)
    }

    /// What the port's storage is to hold for the values in effect now;
    /// `None` for a port that is not a BACnet/SC port.
    pub(crate) fn sc_snapshot(&self) -> Option<ScPortSnapshot> {
        Some(self.sc_port()?.snapshot(None))
    }

    /// Put into effect what the link prepared, all or none, for a token
    /// that is this port's owner's and names this port's activation, on a
    /// port that still takes changes: swap it in, and take the values as
    /// the ones in effect. `prepared` must be for this port and for the
    /// change generation it has now, and its values must be what waits
    /// (`files` is what the certificate Files hold), so what goes into
    /// effect is exactly what was checked, built on and decided for.
    /// Anything else is refused with SERVICES / SERVICE_REQUEST_DENIED:
    /// nobody decided on what waits now. A link that refuses the swap
    /// leaves the values waiting and is answered as a B/IP port's refusal
    /// is, PROPERTY / INVALID_CONFIGURATION_DATA (Clause 16.4.1.3.1).
    ///
    /// The work on the link's connections comes back, for the caller to
    /// run once its reply is out.
    pub(crate) fn activate_sc_changes(
        &mut self,
        change: ScPortChange<'_>,
        prepared: ScPortPrepared,
        files: Option<ScPortCertificatePems>,
    ) -> Result<ScPortReconnect, Error> {
        let oid = self.oid;
        let takes = self.sc_takes_changes();
        let decided = |sc: &ScPort| {
            change.port == oid
                && prepared.port == oid
                && change.kind == ScPortChangeKind::Activate
                && sc.owned_by(change.owner)
                && sc.changes.generation == prepared.generation
                && takes
                && sc.changes.waits()
                && sc.changes.waiting(files).as_ref() == Some(&prepared.changes)
        };
        let Some(sc) = self.sc.as_deref_mut().filter(|sc| decided(sc)) else {
            return Err(common::protocol_error(
                ErrorClass::SERVICES,
                ErrorCode::SERVICE_REQUEST_DENIED,
            ));
        };
        let state = &mut sc.changes;
        let moved_on = state.moved_on()?;
        let ScPortPrepared { changes, swap, .. } = prepared;
        let reconnect = match swap.swap() {
            Ok(reconnect) => reconnect,
            Err(refusal) => {
                let details = logged(&refusal.details);
                log_debug!(object = %oid, details = ?details, "BACnet/SC port activation refused");
                return Err(common::protocol_error(
                    ErrorClass::PROPERTY,
                    ErrorCode::INVALID_CONFIGURATION_DATA,
                ));
            }
        };
        // Only a part that changed is a change's from here on: the other
        // still follows the configuration at the next start.
        state.certificates_changed |= changes_certificates(&changes);
        state.settings_changed |= changes_settings(&changes);
        if let Some(enable) = changes.direct_initiate {
            state.initiate_off = !enable;
        }
        if let Some(enable) = changes.direct_accept {
            state.accept_off = !enable;
        }
        if let Some(certificates) = changes.certificates {
            state.activated = certificates;
            state.differs = [false; 3];
        }
        state.pending = ScPortChanges::default();
        state.generation = moved_on;
        Ok(reconnect)
    }
}
