//! A server's BACnet/SC ports at its start (#2852, design note §6.6): what
//! each port's storage holds is put in force before the database is
//! served, and the start decides, once, whether the server puts written
//! changes into effect ([`ScPortActivation`]).
//!
//! **Every start that publishes a port passes here**: a server on a link of
//! its own (each builder, and `BACnetServer::start`), and a server seated
//! on an endpoint's node, whose node published the ports. Its place in
//! the start is after the link's start and before target Audit installs,
//! while the database is still the start's own (the start's phases). A
//! restart, WARMSTART's included, is a new start, made by the application
//! the handler belongs to, and passes here again.
//!
//! **The order, for each port** ([`prepare`], no guard held, nothing
//! shared yet):
//!
//! 1. From protocol revision 24, check what the server and the link were
//!    given ([`sc_port_claim`]); then load what storage holds, on the
//!    blocking pool. A load that fails refuses the start.
//! 2. The record says who put each of its two parts there, the
//!    certificates and the direct-connect settings. A part a start saved
//!    of its configuration ([`ScPortOrigin::Configured`], step 4) follows
//!    the configuration again, so a CA taken out of it is no longer
//!    trusted; a part an activation stored ([`ScPortOrigin::Changed`])
//!    wins ([`ScPortAtStart::over`]), and when it differs from what the
//!    link was built with, that is logged at warn, the certificates' with
//!    both sets' fingerprints. A record with no changed part counts as
//!    nothing stored ([`stored_change`]). With one to run, have the link
//!    check the whole set and build what would run it
//!    ([`ScPortAtStart::restore`]): the TLS library's start verdict, by
//!    the system clock. Any refusal refuses the start, naming the port and
//!    the reason, and the link's certificates never stand in for refused
//!    stored ones. A certificate whose only fault is its date runs all the
//!    same; the start logs it at warn and Command_Validation_Result shows
//!    it. A port that lends its hub runs its link's certificates, and its
//!    storage keeps the ones a change put there, unrun.
//! 3. From protocol revision 24, check the certificates and the key the
//!    link now runs on, and build the signing request the port's File
//!    serves (§6.8). A key it can't be signed with refuses the start.
//! 4. The probe: for a port that can take changes on a server with storage
//!    and a ReinitializeDevice handler, save what storage is to hold now
//!    (each part as a change stored it, or else as the link was built,
//!    marked as such) through the server's one counted save. Storage that
//!    says it can never make a save durable refuses a claim of revision 24
//!    (Decision (maintainer, 2026-12-16)); the first save that fails in any
//!    other way turns activation off for every port, at warn, with the
//!    storage's words.
//!
//! **Before the first connection.** The SC server builder, and a node, the
//! endpoint's or Python's, whose hub link dials through the port's TLS
//! configuration (`ScPortTls`, feature `sc-tls`), make the checks of steps
//! 1 and 3, put the stored set in force on it and probe the storage before
//! that dial ([`restore_before_dial`]), with the same refusals; the start
//! then finds the set running. A link that did not do so refuses a stored
//! set at step 2: it has connected under what it was built with.
//!
//! Then, holding the database ([`Prepared::install`]), the server takes
//! its ports ([`own_sc_ports_internal`](bacnet_objects::database::ObjectDatabase::own_sc_ports_internal),
//! with the start's [`ScPortActivation`]) and puts each set in force with
//! its own token: the link's swap, the copy in effect, the direct-connect
//! settings and the certificate Files. The links' reconnects run once
//! nothing is held.

use std::sync::Arc;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{
    ScPortAtStart, ScPortChange, ScPortChangeKind, ScPortInForce, ScPortOrigin, ScPortPersistence,
    ScPortSaveError, ScPortSnapshot,
};
use bacnet_types::error::{Error, Refusal};
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::{
    ScPortBeforeDial, ScPortCertificatePems, ScPortReconnect, ScPortRefusal, ScPortRestore,
    ScPortSettings,
};
use tracing::{debug, info, warn};

use super::sc_port_activation::{Saves, save};
use super::{ServerConfig, sc_port_claim};
use crate::sc_port_change::ScPortActivation;

/// What the start hands the server for its BACnet/SC ports: the lease its
/// tokens borrow (none when it holds no such port), what it decided about
/// activation, and the count of its saves, its probe's included.
#[derive(Default)]
pub(in crate::server) struct StartedScPorts {
    pub(in crate::server) owner: Option<Arc<()>>,
    pub(in crate::server) activation: ScPortActivation,
    pub(in crate::server) saves: Arc<Saves>,
}

/// One port, checked and probed with no guard held.
struct Ready {
    port: ObjectIdentifier,
    /// What goes in force: each part as a change stored it or, without
    /// one, as the link was built; none when the link names nothing.
    in_force: Option<ScPortInForce>,
    /// What the link built to run a set with a changed part; none without
    /// one.
    restored: Option<ScPortRestore>,
    /// The signing request the port's File serves; empty below protocol
    /// revision 24, where there is no File.
    signing_request: Vec<u8>,
}

/// Every port, ready to be put in force ([`install`](Self::install)).
pub(in crate::server) struct Prepared {
    ports: Vec<Ready>,
    activation: ScPortActivation,
    saves: Arc<Saves>,
}

/// The whole start for `db`, the start's own: [`prepare`], then
/// [`Prepared::install`], then the links' reconnects. A refusal names the
/// port and why.
pub(in crate::server) async fn start(
    db: &mut ObjectDatabase,
    config: &ServerConfig,
) -> Result<StartedScPorts, Error> {
    let ports = db.sc_ports_at_start_internal();
    let prepared = prepare(ports, config).await?;
    let (started, reconnects) = prepared.install(db)?;
    for reconnect in reconnects {
        reconnect.run();
    }
    Ok(started)
}

/// Load, check and probe each of `ports` with no guard held: see the
/// module.
pub(in crate::server) async fn prepare(
    ports: Vec<ScPortAtStart>,
    config: &ServerConfig,
) -> Result<Prepared, Error> {
    let saves = Arc::new(Saves::default());
    let mut ready = Vec::with_capacity(ports.len());
    for port in &ports {
        ready.push(ready_port(port, config).await?);
    }
    let mut probed = None;
    if let Some(storage) = config.sc_port_storage() {
        for (port, ready) in ports.iter().zip(&ready) {
            // The checks above found that such a port takes changes, and
            // the certificates it runs.
            let (true, Some(in_force)) = (sc_port_claim::applies(port), &ready.in_force) else {
                continue;
            };
            if let Some(error) = probe(&saves, storage, port, in_force).await? {
                probed = Some(Err((port.port, error)));
                break;
            }
            probed = Some(Ok(()));
        }
    }
    let activation = config.sc_port_activation(probed);
    Ok(Prepared {
        ports: ready,
        activation,
        saves,
    })
}

/// The start's save of what the storage of `port`, whose claim asks for
/// some, is to hold with `in_force` in force, with no guard held. Storage
/// that can never make a save durable refuses the claim (Decision
/// (maintainer, 2026-12-16): "Refuse if it never can"). Any other failure
/// comes back, for the caller to run the port read-only: a full disk may be
/// emptied, and the device keeps its place on the network meanwhile.
async fn probe(
    saves: &Arc<Saves>,
    storage: &Arc<dyn ScPortPersistence>,
    port: &ScPortAtStart,
    in_force: &ScPortInForce,
) -> Result<Option<Error>, Error> {
    match save(saves, storage, port.port, in_force.record()).await {
        Ok(()) => Ok(None),
        Err(ScPortSaveError::Failed(error)) => Ok(Some(error)),
        Err(ScPortSaveError::NeverDurable(why)) => Err(sc_port_claim::refused(
            port,
            &format!(
                "its storage can never make a save durable ({why}), and a certificate a peer \
                 activates has to outlive a restart: give the server other storage"
            ),
        )),
    }
}

/// `port` loaded, checked against its link and, with a set stored, built
/// on by it.
async fn ready_port(port: &ScPortAtStart, config: &ServerConfig) -> Result<Ready, Error> {
    let at = port.port;
    if sc_port_claim::applies(port) && !port.has_link() {
        return Err(sc_port_claim::refused(
            port,
            "it is not the port of the server's own BACnet/SC link, so nothing could put a \
             peer's changes into effect",
        ));
    }
    sc_port_claim::check_settings(port, port.shares_link, config, port.settings())?;
    let stored = match &config.sc_port_persistence {
        Some(storage) => stored_change(storage, port).await?,
        None => None,
    };
    let material = || {
        let request = || port.signing_request();
        let request = sc_port_claim::check_material(port, port.link_certificates(), request)?;
        if sc_port_claim::applies(port) && !port.takes_changes {
            return Err(sc_port_claim::refused(
                port,
                "its link can't put changes into effect: every connection it makes has to go \
                 through one port TLS configuration (ScPortTls)",
            ));
        }
        Ok(request)
    };
    let Some(stored) = stored else {
        return Ok(Ready {
            port: at,
            signing_request: material()?,
            in_force: port.configured(),
            restored: None,
        });
    };
    if port.shares_link {
        return Err(refused(
            at,
            "it shares its link with another port, which runs one set of values".into(),
        ));
    }
    let set_refused = set_refused(port, &stored);
    let in_force = port.over(stored).map_err(&set_refused)?;
    let restored = match in_force.runs_a_change() {
        true => Some(port.restore(&in_force).map_err(&set_refused)?),
        false => None,
    };
    if let Some(expired) = (restored.as_ref()).and_then(|run| run.outside_validity.as_ref()) {
        warn!(
            port = %at,
            refusal = %described(expired),
            "BACnet/SC port: the operational certificate is outside its validity period; it \
             runs all the same"
        );
    }
    let signing_request = material()?;
    let link = port.link_certificates().ok();
    log_certificates(at, &in_force, link.as_ref());
    log_settings(at, &in_force, port.built_enables());
    log_kept(at, &in_force, link.as_ref());
    Ok(Ready {
        port: at,
        in_force: Some(in_force),
        restored,
        signing_request,
    })
}

/// Say at warn, with both sets' fingerprints, that the certificates an
/// activation stored for the port `at` run in place of other ones its link
/// was built with, `link` (none when it names none): how an operator who
/// changed the configuration sees that it isn't running. Silent where the
/// link's own run, as they do wherever no change's win, and on a link that
/// has taken the stored ones already, as before a first connection.
fn log_certificates(
    at: ObjectIdentifier,
    in_force: &ScPortInForce,
    link: Option<&ScPortCertificatePems>,
) {
    let certificates = in_force.certificates();
    if !same_certificates(&certificates, link) {
        warn!(
            port = %at,
            stored = %fingerprints(Some(&certificates)),
            configured = %fingerprints(link),
            "BACnet/SC port: the certificates an activation stored differ from those the link \
             was built with; the stored ones run, and the configured ones are ignored until \
             the port's storage is cleared"
        );
    }
}

/// The same for the direct-connect settings, against the functions the
/// link was `built` for, which are the settings wherever no change's win.
fn log_settings(at: ObjectIdentifier, in_force: &ScPortInForce, built: [bool; 2]) {
    if in_force.enables() != built {
        warn!(
            port = %at,
            stored = %enables(in_force.enables()),
            configured = %enables(built),
            "BACnet/SC port: the direct-connect settings an activation stored differ from \
             those the link was built with; the stored ones run, and the configured ones are \
             ignored until the port's storage is cleared"
        );
    }
}

/// Say at info, with both sets' fingerprints, that the storage of a port
/// that lends its hub keeps certificates the port doesn't run (Decision
/// (lead, 2026-12-14)), when they are not the link's anyway.
fn log_kept(at: ObjectIdentifier, in_force: &ScPortInForce, link: Option<&ScPortCertificatePems>) {
    if let Some(kept) = &in_force.kept
        && !same_certificates(kept, link)
    {
        info!(
            port = %at,
            stored = %fingerprints(Some(kept)),
            configured = %fingerprints(link),
            "BACnet/SC port: the port lends its hub, so it runs the certificates its link \
             was built with; the ones an activation stored stay in its storage, and run once \
             the port lends no hub"
        );
    }
}

impl Prepared {
    /// With `db` held: take its BACnet/SC ports for the server, with the
    /// start's activation, and put each port's set in force with the
    /// server's own token. The links' reconnects come back, to run once
    /// nothing is held.
    pub(in crate::server) fn install(
        self,
        db: &mut ObjectDatabase,
    ) -> Result<(StartedScPorts, Vec<ScPortReconnect>), Error> {
        let Self {
            ports,
            activation,
            saves,
        } = self;
        let owner = db.own_sc_ports_internal(activation.activates());
        // What the server reports is what it holds: with the ports held by
        // another lease it activates nothing.
        let activation = match (&owner, activation) {
            (None, ScPortActivation::Activates) => {
                warn!(
                    "BACnet/SC port changes can't be activated: another server holds this \
                     database's ports, so this one takes none of their changes"
                );
                ScPortActivation::NoPortTakesChanges
            }
            (_, activation) => activation,
        };
        log_activation(&activation);
        let mut reconnects = Vec::new();
        for Ready {
            port,
            in_force,
            restored,
            signing_request,
        } in ports
        {
            let Some(in_force) = in_force else {
                continue;
            };
            let (swap, expired) = match restored {
                Some(restored) => (Some(restored.swap), restored.outside_validity),
                None => (None, None),
            };
            let Some(owner) = &owner else {
                if swap.is_none() {
                    // What the link was built with runs already.
                    continue;
                }
                return Err(refused(
                    port,
                    "another server holds the port, so its stored values can't be put in \
                     force"
                        .into(),
                ));
            };
            let token = ScPortChange::new_internal(owner, port, ScPortChangeKind::Start);
            let reconnect = db
                .start_sc_port_internal(token, &in_force, &signing_request, swap, expired.as_ref())
                .map_err(|error| {
                    refused(
                        port,
                        format!("its values could not be put in force: {error}"),
                    )
                })?;
            reconnects.push(reconnect);
        }
        let started = StartedScPorts {
            owner,
            activation,
            saves,
        };
        Ok((started, reconnects))
    }
}

/// Say what the start decided about activation: at info when changes can
/// be activated, at warn with the reason when a probe failed.
fn log_activation(activation: &ScPortActivation) {
    const READ_ONLY: &str = "each port's settings, Command and certificate Files stay read-only";
    match activation {
        ScPortActivation::Activates => info!("BACnet/SC port changes can be activated"),
        ScPortActivation::StorageRefused { port, error } => warn!(
            %port,
            %error,
            "BACnet/SC port changes can't be activated on this storage: the start's save \
             failed, so {READ_ONLY}"
        ),
        _ => {}
    }
}

/// Before the first dial of `link`, the BACnet/SC link `ports` will be
/// published on (a database's, from
/// [`sc_ports_at_start_internal`](ObjectDatabase::sc_ports_at_start_internal)):
/// check what a claim of protocol revision 24 asks of it and of the server
/// `config` ([`sc_port_claim`]), and put the set the server's storage holds
/// for the port in force on the link (Decision (lead, 2026-12-13)). The
/// one rule of the SC server builder, of an endpoint's node and of Python's
/// (Decision (lead, 2026-12-16)), the node's store being its server
/// builder's (Decision (maintainer, 2026-12-14)). The server's start then
/// finds the set running.
///
/// For a link with no direct function. The refusals of a stored set are
/// the start's: storage that can't be read, a set stored for a port that
/// shares the link, a direct-connect setting stored on, and a set the link
/// refuses (the TLS library's start verdict, by the system clock); each
/// names the port. A port that lends its hub takes only the stored
/// settings. Stored certificates that differ from those the link was built
/// with are logged at warn here, where those still show. With no storage,
/// or no change stored, the link keeps what it was built with. Holds no
/// guard.
///
/// Last, the storage is asked for the save the start probes it with
/// ([`probe`]), so that storage which can never keep a change refuses the
/// claim before anything connects. A dial that then fails leaves that
/// record behind, which changes nothing: it says what the storage said
/// already, or what the configuration gives, for the next start to replace.
pub(in crate::server) async fn restore_before_dial(
    ports: &[ScPortAtStart],
    config: &ServerConfig,
    link: &dyn ScPortBeforeDial,
) -> Result<(), Error> {
    // The start refuses a port that was lent the same link view as
    // another; nothing is lent yet, but every BACnet/SC port of a builder's
    // database is published on its one link, so any second port shares it.
    // Counting ports can refuse more than the start would, never less.
    let shared = ports.len() > 1;
    let settings = link.settings();
    for port in ports {
        sc_port_claim::check_settings(port, shared, config, &settings)?;
    }
    let restored = match &config.sc_port_persistence {
        Some(storage) => restore_stored(ports, storage, link).await?,
        None => None,
    };
    for port in ports {
        sc_port_claim::check_material(port, link.certificates(), || link.signing_request())?;
    }
    let Some(storage) = config.sc_port_storage() else {
        return Ok(());
    };
    for port in ports.iter().filter(|port| sc_port_claim::applies(port)) {
        // One port at most: the checks above refuse a claim for two.
        let configured;
        let in_force = match &restored {
            Some(restored) => restored,
            None => {
                let built = link
                    .certificates()
                    .map_err(|refusal| sc_port_claim::refused(port, &described(&refusal)))?;
                configured = ScPortInForce::configured(built, built_enables(&settings));
                &configured
            }
        };
        // No server counts this save yet, so nothing waits for it at a
        // stop: the start awaits it here.
        if let Some(error) = probe(&Arc::default(), storage, port, in_force).await? {
            debug!(
                port = %port.port,
                %error,
                "BACnet/SC port: the storage refused a save before the link's first dial; the \
                 start asks it again and decides"
            );
        }
    }
    Ok(())
}

/// Direct initiate and direct accept as a link with `settings` was built
/// for them.
fn built_enables(settings: &ScPortSettings) -> [bool; 2] {
    [
        settings.direct_initiate,
        settings.direct_accept_uris.is_some(),
    ]
}

/// The stored set's half of [`restore_before_dial`]: what is in force on
/// the link from storage, and what storage goes on keeping; `None` with no
/// change stored.
async fn restore_stored(
    ports: &[ScPortAtStart],
    storage: &Arc<dyn ScPortPersistence>,
    link: &dyn ScPortBeforeDial,
) -> Result<Option<ScPortInForce>, Error> {
    let mut found = None;
    for port in ports {
        let loaded = stored_change(storage, port).await?;
        found = found.or(loaded.map(|set| (port, set)));
    }
    let Some((port, stored)) = found else {
        return Ok(None);
    };
    let at = port.port;
    if ports.len() > 1 {
        return Err(refused(
            at,
            "it shares its link with another port, which runs one set of values".into(),
        ));
    }
    let set_refused = set_refused(port, &stored);
    let (given, built) = (link.certificates(), built_enables(&link.settings()));
    let in_force =
        ScPortInForce::over(stored, given.clone(), built, port.lends_hub).map_err(&set_refused)?;
    if in_force.runs_a_change() {
        let changes = in_force.to_restore(built).map_err(&set_refused)?;
        link.restore_stored(&changes).map_err(&set_refused)?;
    }
    // The rest is the server's start's to say, on the same link.
    log_certificates(at, &in_force, given.ok().as_ref());
    Ok(Some(in_force))
}

/// What `storage` holds for `port`, when a change put any part of it there.
/// `None` with nothing stored, and for a record a start saved of its
/// configuration alone: the configuration may have been changed since, so
/// its own set runs, and the probe saves that in the record's place
/// (Decision (lead, 2026-12-16)).
///
/// Storage that can't be read is refused, whatever it holds. So is a record
/// with something other than certificates in it, which no start and no
/// change saved, when the link is not asked about them: those the
/// configuration gave, and those a port that lends its hub keeps. Nothing
/// from them would run now, but storage that gives back what it was not
/// given can't be trusted with the next change. Configured certificates
/// that no longer fit the link's key are no fault: the configuration
/// replaced them.
async fn stored_change(
    storage: &Arc<dyn ScPortPersistence>,
    port: &ScPortAtStart,
) -> Result<Option<ScPortSnapshot>, Error> {
    let at = port.port;
    let stored = load(storage, at)
        .await
        .map_err(|error| refused(at, format!("its storage could not be read: {error}")))?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let changed = |origin| origin == ScPortOrigin::Changed;
    let link_judges = changed(stored.certificates_origin) && !port.lends_hub;
    if !link_judges && !holds_certificates(&stored) {
        return Err(refused(
            at,
            "its storage holds something other than the certificates saved there".into(),
        ));
    }
    let any = changed(stored.certificates_origin) || changed(stored.settings_origin);
    Ok(any.then_some(stored))
}

/// Whether `snapshot` holds an operational certificate, and each issuer
/// slot that isn't empty one certificate, as the TLS library's PEM reader
/// takes them. Not its certificate parser, which refuses a version 1 root
/// that a link may well run on.
#[cfg(feature = "sc-tls")]
fn holds_certificates(snapshot: &ScPortSnapshot) -> bool {
    let one = |pem: &[u8]| bacnet_transport::sc_tls::certificate_sha256(pem).is_some();
    let issuers = &snapshot.issuer_certificates;
    one(&snapshot.operational_certificate) && issuers.iter().all(|pem| pem.is_empty() || one(pem))
}

/// Without a TLS library nothing here reads a certificate: only a missing
/// operational certificate shows.
#[cfg(not(feature = "sc-tls"))]
fn holds_certificates(snapshot: &ScPortSnapshot) -> bool {
    !snapshot.operational_certificate.is_empty()
}

/// What `storage` holds for `port`, read on the blocking pool.
async fn load(
    storage: &Arc<dyn ScPortPersistence>,
    port: ObjectIdentifier,
) -> Result<Option<ScPortSnapshot>, Error> {
    let storage = Arc::clone(storage);
    match tokio::task::spawn_blocking(move || storage.load(port)).await {
        Ok(loaded) => loaded,
        Err(_) => Err(Error::invalid_config("the load panicked")),
    }
}

/// The start's refusal of the set `port` would run with `stored` in its
/// storage, from the link's refusal. Where the certificates would be the
/// link's own, what to correct may be in its configuration.
fn set_refused(
    port: &ScPortAtStart,
    stored: &ScPortSnapshot,
) -> impl Fn(ScPortRefusal) -> Error + use<> {
    let at = port.port;
    let from_storage = stored.certificates_origin == ScPortOrigin::Changed && !port.lends_hub;
    move |refusal| {
        let why = described(&refusal);
        if from_storage {
            return refused(at, format!("the stored values were refused: {why}"));
        }
        Error::InvalidConfig(Refusal::text(format!(
            "BACnet/SC port {}: the direct-connect settings stored for it and the certificates \
             its link was built with can't run together: {why}; the start is refused: correct \
             the link's configuration, or clear the port's storage",
            at.instance_number()
        )))
    }
}

/// The start's refusal for `port`, saying why: the configured values
/// never stand in for what is stored (§6.6).
fn refused(port: ObjectIdentifier, why: String) -> Error {
    Error::InvalidConfig(Refusal::text(format!(
        "BACnet/SC port {}: {why}; the start is refused, and the certificates the link \
         was built with do not stand in: correct or clear the port's storage",
        port.instance_number()
    )))
}

/// `refusal` in a few words, the link's escaped and cut short, as the
/// activation's logs show them.
pub(super) fn described(refusal: &ScPortRefusal) -> String {
    let (class, code) = refusal.error;
    let mut words: &str = &refusal.details;
    if words.len() > MAX_WORDS {
        let mut end = MAX_WORDS;
        while !words.is_char_boundary(end) {
            end -= 1;
        }
        words = &words[..end];
    }
    match refusal.property {
        Some(property) => format!("{class} / {code} for {property}: {words:?}"),
        None => format!("{class} / {code}: {words:?}"),
    }
}

/// The most octets of a link's words a start's refusal or log shows.
const MAX_WORDS: usize = 512;

/// Direct initiate and direct accept, on or off, for a log line.
fn enables([initiate, accept]: [bool; 2]) -> String {
    let word = |on: bool| if on { "on" } else { "off" };
    format!("initiate {}, accept {}", word(initiate), word(accept))
}

/// Whether `certificates` and `link` (none when the link names none) hold
/// the same certificates, slot by slot, for what a start says of them. Not
/// whether their PEM text is the same: a peer's tool may end its lines or
/// break them another way than the link's own.
fn same_certificates(
    certificates: &ScPortCertificatePems,
    link: Option<&ScPortCertificatePems>,
) -> bool {
    let Some(link) = link else {
        return false;
    };
    let [first, second] = &certificates.issuers;
    let [link_first, link_second] = &link.issuers;
    same_certificate(&certificates.operational, &link.operational)
        && same_certificate(first, link_first)
        && same_certificate(second, link_second)
}

#[cfg(feature = "sc-tls")]
fn same_certificate(one: &[u8], other: &[u8]) -> bool {
    use bacnet_transport::sc_tls::certificate_sha256;
    one == other
        || certificate_sha256(one).is_some_and(|one| certificate_sha256(other) == Some(one))
}

/// Without a TLS library nothing here reads a certificate: only the same
/// text is known to hold the same one.
#[cfg(not(feature = "sc-tls"))]
fn same_certificate(one: &[u8], other: &[u8]) -> bool {
    one == other
}

/// The SHA-256 fingerprint of each certificate of `pems`, operational
/// first, for a log line: `-` for an empty slot, `?` for one the TLS
/// library does not take as one certificate.
fn fingerprints(pems: Option<&ScPortCertificatePems>) -> String {
    let Some(pems) = pems else {
        return String::from("(the link names none)");
    };
    let [first, second] = &pems.issuers;
    [&pems.operational, first, second]
        .map(|pem| fingerprint(pem))
        .join(" ")
}

/// The SHA-256 fingerprint of each of `certificates`, named, for an
/// activation's Audit record and log line: what is in effect on a port, read
/// from its copy in effect (`sc_port_certificates_internal`), not what its
/// storage holds. Without a TLS library it gives each one's length.
pub(in crate::server) fn in_effect(certificates: &ScPortCertificatePems) -> String {
    #[cfg(feature = "sc-tls")]
    const SAYS: &str = "SHA-256 in effect";
    #[cfg(not(feature = "sc-tls"))]
    const SAYS: &str = "certificates in effect (no TLS library to take a digest)";
    let [first, second] = &certificates.issuers;
    format!(
        "{SAYS}: operational {}, issuer 1 {}, issuer 2 {}",
        fingerprint(&certificates.operational),
        fingerprint(first),
        fingerprint(second)
    )
}

#[cfg(feature = "sc-tls")]
fn fingerprint(pem: &[u8]) -> String {
    use std::fmt::Write as _;
    if pem.is_empty() {
        return String::from("-");
    }
    match bacnet_transport::sc_tls::certificate_sha256(pem) {
        Some(digest) => digest.iter().fold(String::new(), |mut hex, octet| {
            let _ = write!(hex, "{octet:02x}");
            hex
        }),
        None => String::from("?"),
    }
}

/// Without a TLS library nothing here can take the digest: the length
/// stands in, which says only whether a slot is empty.
#[cfg(not(feature = "sc-tls"))]
fn fingerprint(pem: &[u8]) -> String {
    match pem.is_empty() {
        true => String::from("-"),
        false => format!("({} octets)", pem.len()),
    }
}
