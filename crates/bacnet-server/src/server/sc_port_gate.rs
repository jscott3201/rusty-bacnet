//! The server's gate on changes to its BACnet/SC ports (#2852, design note
//! §6.3 to §6.5): it recognises a write that would change one, asks
//! [`ServerPolicy::authorize_sc_port_change`](crate::ServerPolicy::authorize_sc_port_change)
//! with no database guard held, and makes the change under the write guard
//! with a token only it can mint.
//!
//! Nothing here allows by default. With no policy that decides such
//! changes, under
//! [`MutationPolicy::DenyAll`](crate::mutation::MutationPolicy::DenyAll),
//! or when the policy says no, the change is
//! refused with SERVICES / SERVICE_REQUEST_DENIED. A change the handler
//! reaches with no decision made for it (the port began to take changes
//! between the two passes, say) is refused the same way: asking then
//! would mean asking under the guard. A refusal is made at the target, as
//! the write's result, so an Audit Reporter records it as it records any
//! failed write.
//!
//! The decisions of a request ([`ScPortWrites`]) are kept by its audit
//! ([`WriteAudit`](super::audit_reporter::WriteAudit)), in the one heap
//! slot it has, and drop with it at the end of the request: the audit
//! is the one observer every write of the request passes under the guard,
//! and its `commit_policy` judges each target again and makes or refuses
//! the change. A write that names no Network Port, on a server with such
//! a port or not, has an empty slot and pays one test of it.
//!
//! A write to a certificate File of such a port (AtomicWriteFile, or a
//! write of File_Size) is such a change too, of the File's kind
//! (`sc_port_files`). A port whose declaration lends a hub refuses those
//! before the policy is asked (design note §6.7), and so are octets the
//! TLS library does not take as a certificate.
//!
//! An activation's passes, its storage and its reconnect are in
//! `sc_port_activation`. A VALIDATE_CHANGES has the link check a copy of
//! what waits after the policy's decision, with no guard held, and the
//! port records that verdict under the guard only for the generation it
//! was made on.
//!
//! The lease the tokens borrow is the one the database gave this server at
//! start, and the database gives no second one while it is alive. Objects,
//! handlers and application code hold the database, never the lease, so no
//! write they make can carry a token.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use bacnet_device_core::write::{WriteTarget, gate_and_decode_write, relinquish};
use bacnet_encoding::npdu::NpduAddress;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::host::{
    ScCertificateFileSteps, ScPortChange, ScPortChangeSteps, ScPortTarget, ScPortVerdict,
};
use bacnet_objects::network_port::ScPortChangeKind;
use bacnet_services::wpm::{WritePropertyMultipleCursor, WritePropertyMultipleEvent};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::port::{TransportPort, TransportProvenance};
use bacnet_transport::warn_throttle::WarnThrottle;
use bacnet_transport::warn_throttled;
use bacnet_types::MacAddr;
use bacnet_types::enums::{
    ErrorClass, ErrorCode, NetworkPortCommand, ObjectType, PropertyIdentifier,
};
use bacnet_types::error::Error;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use tokio::sync::RwLock;
use tracing::info;

use super::ServerConfig;
use super::request_services::RequestServices;
use super::requests::ask_policy;
use crate::mutation::MutationTrust;
use crate::sc_port_change::{ScPortChangeContext, ScPortDecisionCounters, ScPortDecisions};

/// SERVICES / SERVICE_REQUEST_DENIED: nobody allowed the change.
pub(super) fn denied() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED)
}

/// Whether a WriteProperty request names a Network Port object or a File
/// object, the two that can hold a BACnet/SC port's settings: its first
/// parameter is the object identifier, context tag 0 with four octets,
/// whose leading ten bits are the type. Every WriteProperty makes these
/// two comparisons, of the request's first four octets as one word; only
/// a match goes on, out of line, to [`decide_write`]. A request this
/// misses, a malformed one included, is written through the object, which
/// refuses a BACnet/SC port's rows and a certificate File's.
#[inline]
pub(in crate::server) fn names_sc_target(service_request: &[u8]) -> bool {
    const fn wanted(object_type: ObjectType) -> u32 {
        0x0C00_0000 | (object_type.to_raw() << 14)
    }
    service_request.first_chunk::<4>().is_some_and(|head| {
        let named = u32::from_be_bytes(*head) & 0xFFFF_C000;
        named == wanted(ObjectType::NETWORK_PORT) || named == wanted(ObjectType::FILE)
    })
}

/// Who asks for a change.
pub(in crate::server) struct Asker<'a> {
    pub(in crate::server) config: &'a ServerConfig,
    pub(in crate::server) source_mac: &'a [u8],
    pub(in crate::server) source_network: Option<&'a NpduAddress>,
    pub(in crate::server) provenance: &'a TransportProvenance,
    pub(in crate::server) invoke_id: u8,
}

/// A decision on one change, made ahead of the write guard.
pub(in crate::server) struct Decided {
    /// The object written: the port, or a certificate File it names.
    pub(super) written: ObjectIdentifier,
    /// The property written; none for a File's data.
    pub(super) property: Option<PropertyIdentifier>,
    pub(super) target: ScPortTarget,
    pub(super) answer: Answer,
    /// For an allowed VALIDATE_CHANGES, the link's verdict on a copy of
    /// what waits, made with no guard held (design note §6.14).
    pub(super) verdict: Option<ScPortVerdict>,
}

/// What was decided on one change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::server) enum Answer {
    /// The policy allowed it.
    Allowed,
    /// The policy refused it, or there is none to ask.
    Denied,
    /// The octets written to a certificate File are more than one holds;
    /// the policy was not asked.
    TooLong,
    /// The TLS library does not take them as a certificate; the policy
    /// was not asked.
    #[cfg(feature = "sc-tls")]
    NotACertificate,
    /// This server was built without a TLS library (`sc-tls`), so nothing
    /// can judge them; the policy was not asked.
    #[cfg(not(feature = "sc-tls"))]
    Unjudged,
}

impl Answer {
    /// The refusal of a change so answered; none when it was allowed.
    fn refusal(self) -> Option<Error> {
        let (class, code) = match self {
            Self::Allowed => return None,
            Self::Denied => return Some(denied()),
            Self::TooLong => (ErrorClass::OBJECT, ErrorCode::FILE_FULL),
            #[cfg(feature = "sc-tls")]
            Self::NotACertificate => (ErrorClass::SECURITY, ErrorCode::CERTIFICATE_MALFORMED),
            #[cfg(not(feature = "sc-tls"))]
            Self::Unjudged => (ErrorClass::SERVICES, ErrorCode::FILE_ACCESS_DENIED),
        };
        Some(Error::protocol(class, code))
    }
}

/// The server's hold on its BACnet/SC ports: see the module.
#[derive(Default)]
pub(in crate::server) struct ScPortGate {
    /// The lease the database gave this server for its BACnet/SC ports;
    /// none when it holds no such port.
    owner: Option<Arc<()>>,
    /// The instances of the certificate Files a write can change, of the
    /// ports held, as their declarations name them. An AtomicWriteFile
    /// that names none of them is no business of this gate. One that
    /// names a certificate File this list misses gets no decision, so the
    /// File handler refuses it as it refuses a write to any File that
    /// lends no storage (SERVICES / FILE_ACCESS_DENIED); that refusal is
    /// not logged as a BACnet/SC port change.
    files: Box<[u32]>,
    pub(super) decisions: ScPortDecisions,
    pub(super) refusals: WarnThrottle,
    /// Held by one activation at a time, from before its save until
    /// storage is back in step with the values in effect
    /// ([`sc_port_activation`](super::sc_port_activation)).
    pub(super) turn: tokio::sync::Mutex<()>,
    /// The saves still running, the start's probe's and the
    /// activations', which stop waits for.
    pub(super) saves: Arc<super::sc_port_activation::Saves>,
    /// Whether the server puts written changes into effect, as its start
    /// decided.
    activation: crate::sc_port_change::ScPortActivation,
    /// Holds a write between its ahead pass and the policy's question.
    #[cfg(test)]
    pub(in crate::server) after_recognition: test_pause::Pause,
    /// Holds a ReinitializeDevice between its ahead pass and its guard.
    #[cfg(test)]
    pub(in crate::server) after_ahead_pass: test_pause::Pause,
    /// Holds it once its activation is decided, ahead of its guard.
    #[cfg(test)]
    pub(in crate::server) after_decision: test_pause::Pause,
    /// Holds it once its storage is saved, ahead of its guard.
    #[cfg(test)]
    pub(in crate::server) after_save: test_pause::Pause,
}

impl ScPortGate {
    /// The gate of a server whose start took the ports of `db` as
    /// `started` says.
    pub(in crate::server) fn new(
        started: super::sc_port_start::StartedScPorts,
        db: &ObjectDatabase,
    ) -> Self {
        let super::sc_port_start::StartedScPorts {
            owner,
            activation,
            saves,
        } = started;
        let files = match owner {
            Some(_) => db.sc_certificate_file_instances(),
            None => Vec::new(),
        };
        Self {
            owner,
            files: files.into(),
            saves,
            activation,
            ..Self::default()
        }
    }

    /// Whether the server puts written changes into effect, as its start
    /// decided.
    pub(in crate::server) fn activation(&self) -> crate::sc_port_change::ScPortActivation {
        self.activation.clone()
    }

    /// Whether an AtomicWriteFile request names a certificate File of a
    /// port held: its first parameter is the File's identifier, under
    /// application tag 12 with four octets. Every AtomicWriteFile makes
    /// this test; on a server with no such port it is one comparison,
    /// and any other File's request goes no further here. A request for a
    /// certificate File this test misses reaches the File handler with
    /// no decision: a certificate File lends no storage, so the handler
    /// refuses it (SERVICES / FILE_ACCESS_DENIED), unlogged as a
    /// BACnet/SC port change.
    #[inline]
    pub(in crate::server) fn names_certificate_file(&self, service_request: &[u8]) -> bool {
        if self.files.is_empty() {
            return false;
        }
        service_request.first_chunk::<5>().is_some_and(|head| {
            let [tag, identifier @ ..] = *head;
            let named = u32::from_be_bytes(identifier);
            tag == 0xC4
                && named >> 22 == ObjectType::FILE.to_raw()
                && self.files.contains(&(named & 0x003F_FFFF))
        })
    }

    /// Whether the server holds a BACnet/SC port at all.
    #[inline]
    pub(in crate::server) fn holds_ports(&self) -> bool {
        self.owner.is_some()
    }

    pub(in crate::server) fn counters(&self) -> ScPortDecisionCounters {
        self.decisions.snapshot()
    }

    /// Ask the policy about one change, count the answer and log it,
    /// without the value. Denied unasked when no policy decides it
    /// ([`ServerConfig::sc_port_change_decider`]).
    pub(super) async fn ask(
        &self,
        asker: &Asker<'_>,
        port: ObjectIdentifier,
        kind: ScPortChangeKind,
        pending: Vec<ScPortChangeKind>,
        generation: Option<u64>,
    ) -> bool {
        let context = ScPortChangeContext {
            source_mac: MacAddr::from_slice(asker.source_mac),
            source_network: asker.source_network.cloned(),
            provenance: asker.provenance.clone(),
            trust: MutationTrust::from_provenance(asker.provenance),
            invoke_id: asker.invoke_id,
            port: port.instance_number(),
            kind,
            pending,
            generation,
        };
        let allowed = match asker.config.sc_port_change_decider() {
            Some(policy) => {
                let ask = |policy: &dyn crate::ServerPolicy, context: &ScPortChangeContext| {
                    policy.authorize_sc_port_change(context)
                };
                ask_policy(policy, context.clone(), ask).await
            }
            None => false,
        };
        self.note(&context, allowed, "the policy's decision");
        allowed
    }

    /// Count and log one decision. Never the value written.
    fn note(&self, context: &ScPortChangeContext, allowed: bool, reason: &'static str) {
        self.decisions.record(context.kind, allowed);
        let principal = context.principal().map(tracing::field::display);
        if allowed {
            info!(
                port = context.port,
                kind = ?context.kind,
                source = ?context.source_mac,
                source_network = context.source_network.as_ref().map(|source| source.network),
                provenance = ?context.provenance,
                principal,
                "BACnet/SC port change allowed"
            );
        } else {
            warn_throttled!(
                self.refusals,
                port = context.port,
                kind = ?context.kind,
                source = ?context.source_mac,
                source_network = context.source_network.as_ref().map(|source| source.network),
                provenance = ?context.provenance,
                principal,
                reason,
                "BACnet/SC port change refused"
            );
        }
    }

    /// Decide the change `found` that a write to `written` would make:
    /// the policy's answer, or none for a certificate change on a port
    /// that lends a hub, which the port refuses whoever asks and which
    /// the policy is therefore not asked about.
    pub(super) async fn decide(
        &self,
        asker: &Asker<'_>,
        (written, property, target): Recognised,
    ) -> Option<Decided> {
        if target.hub_lent {
            return None;
        }
        let allowed = (self.ask(asker, target.port, target.kind, Vec::new(), None)).await;
        let answer = match allowed {
            true => Answer::Allowed,
            false => Answer::Denied,
        };
        Some(Decided {
            written,
            property,
            target,
            answer,
            verdict: None,
        })
    }

    /// Log a change the application makes through its own API
    /// (`sc_port_api`). No policy is asked, since the application owns
    /// the device, and no allow is counted. A call refused for want of a
    /// decision (a write that landed meanwhile moved the generation, or
    /// the target changed under the guard) still counts in `deny_total`,
    /// as any change reached with no decision made for it does.
    pub(super) fn made_by_application(&self, port: ObjectIdentifier, kind: ScPortChangeKind) {
        info!(
            port = port.instance_number(),
            ?kind,
            "BACnet/SC port change made by the application"
        );
    }

    /// Say why octets written to a certificate File are refused with the
    /// policy unasked. Never the octets.
    pub(super) fn refuse_unasked(&self, target: &ScPortTarget, reason: &'static str) {
        warn_throttled!(
            self.refusals,
            port = target.port.instance_number(),
            kind = ?target.kind,
            reason,
            "BACnet/SC port change refused"
        );
    }

    /// Refuse a certificate change on a port whose declaration lends a
    /// hub, and say why: the hub's TLS configuration is the
    /// application's, which this object cannot change.
    pub(super) fn refuse_hub_lent(&self, target: &ScPortTarget) {
        warn_throttled!(
            self.refusals,
            port = target.port.instance_number(),
            kind = ?target.kind,
            reason = "the port lends a hub, whose certificates are the application's",
            "BACnet/SC port change refused"
        );
    }

    /// Refuse a change the handler reached with no decision made for it.
    pub(super) fn refuse_undecided(&self, port: ObjectIdentifier, kind: ScPortChangeKind) -> Error {
        self.decisions.record(kind, false);
        warn_throttled!(
            self.refusals,
            port = port.instance_number(),
            ?kind,
            reason = "no decision was made for it",
            "BACnet/SC port change refused"
        );
        denied()
    }

    /// The token for one change, under the write guard.
    pub(super) fn token(
        &self,
        port: ObjectIdentifier,
        kind: ScPortChangeKind,
    ) -> Option<ScPortChange<'_>> {
        let owner = self.owner.as_ref()?;
        Some(ScPortChange::new(owner, port, kind))
    }
}

/// A change a write would make, as recognised under a read guard: the
/// object written, the property (none for a File's data) and the change.
pub(super) type Recognised = (ObjectIdentifier, Option<PropertyIdentifier>, ScPortTarget);

/// The decisions for a WriteProperty that names a Network Port, made
/// after `authorize_mutation` allowed the write: the one change it would
/// make to a BACnet/SC port that takes it now, decided, or none. `None`
/// on a server that holds no such port. The read guard is gone before the
/// policy is asked.
///
/// A write that is no such change now gets empty decisions all the same,
/// so its target is still judged under the guard: a port that began to
/// take changes meanwhile refuses it as undecided. A value the row can
/// never hold needs no decision: the guarded pass answers it, after the
/// audit has seen the attempt.
pub(in crate::server) async fn decide_write<T: TransportPort + 'static>(
    services: &RequestServices<T>,
    asker: Asker<'_>,
    service_request: &[u8],
) -> Option<ScPortWrites> {
    let gate = &services.sc_ports;
    if !gate.holds_ports() {
        return None;
    }
    let found = match WritePropertyRequest::decode(service_request) {
        Ok(request) => {
            let db = services.db.read().await;
            let (oid, property) = (request.object_identifier, request.property_identifier);
            let index = request.property_array_index;
            recognise(&db, oid, property, index, &request.property_value)
        }
        Err(_) => None,
    };
    #[cfg(test)]
    gate.after_recognition.wait().await;
    let mut decided = Vec::new();
    if let Some(found) = found {
        decided.extend(gate.decide(&asker, found).await);
    }
    validated(&services.db, &mut decided).await;
    Some(ScPortWrites::new(gate, decided))
}

/// For each VALIDATE_CHANGES allowed, the link's verdict, made on a copy
/// of what waits taken under a read guard, with no guard held: the TLS
/// library's work never runs under the database guard (§6.14). The port
/// records it only while its change generation is still the copy's.
async fn validated(db: &RwLock<ObjectDatabase>, decided: &mut [Decided]) {
    let validates = ScPortChangeKind::Command(NetworkPortCommand::VALIDATE_CHANGES);
    for decided in decided.iter_mut() {
        if decided.answer == Answer::Allowed && decided.target.kind == validates {
            let copy = db.read().await.sc_port_copy(&decided.target.port);
            decided.verdict = copy.map(|copy| copy.validate());
        }
    }
}

/// The change a write would make to a BACnet/SC port that takes it now,
/// once it passes the checks its handler makes ahead of the object.
fn recognise(
    db: &ObjectDatabase,
    oid: ObjectIdentifier,
    property: PropertyIdentifier,
    index: Option<u32>,
    value: &[u8],
) -> Option<Recognised> {
    let value = gate_and_decode_write(db.get(&oid)?, property, index, value).ok()?;
    let target = db.sc_port_change_kind(&oid, property, &value);
    Some((oid, Some(property), target.ok()??))
}

/// [`decide_write`] for a WritePropertyMultiple on a server that holds a
/// BACnet/SC port, boxed and out of line: its attempts that would change
/// such a port, in wire order, each decided up to the first the policy
/// refuses. `limit` is how many leading attempts `authorize_mutation`
/// allowed, when it was asked ahead: the handler stops at the next, so
/// nothing past it is asked about. A value a row can never hold needs no
/// decision, and the walk goes on past it; so does a certificate change
/// on a port that lends a hub.
#[inline(never)]
pub(in crate::server) fn decide_attempts<'a, T: TransportPort + 'static>(
    services: &'a RequestServices<T>,
    asker: Asker<'a>,
    service_request: &'a [u8],
    limit: Option<usize>,
) -> Pin<Box<dyn Future<Output = ScPortWrites> + Send + 'a>> {
    Box::pin(async move {
        let gate = &services.sc_ports;
        let found = {
            let db = services.db.read().await;
            let mut cursor = WritePropertyMultipleCursor::new(service_request);
            let mut found = Vec::new();
            let mut reached = 0;
            while let Ok(Some(event)) = cursor.next_event() {
                let WritePropertyMultipleEvent::WriteAttempt(attempt) = event else {
                    continue;
                };
                if limit.is_some_and(|limit| reached >= limit) {
                    break;
                }
                reached += 1;
                let reference = &attempt.reference;
                let oid = reference.object_identifier;
                let property = PropertyIdentifier::from_raw(reference.property_identifier);
                let index = reference.property_array_index;
                // The handler stops at an attempt that fails these checks.
                let Some(object) = db.get(&oid) else { break };
                let Ok(value) = gate_and_decode_write(object, property, index, &attempt.value)
                else {
                    break;
                };
                // An error here is a Command value that is no enumeration:
                // the guarded pass answers it, and the walk goes on.
                if let Ok(Some(target)) = db.sc_port_change_kind(&oid, property, &value) {
                    found.push((oid, Some(property), target));
                }
            }
            found
        };
        #[cfg(test)]
        gate.after_recognition.wait().await;
        let mut decided = Vec::with_capacity(found.len());
        for found in found {
            let Some(made) = gate.decide(&asker, found).await else {
                continue;
            };
            let allowed = made.answer == Answer::Allowed;
            decided.push(made);
            if !allowed {
                break;
            }
        }
        validated(&services.db, &mut decided).await;
        ScPortWrites::new(gate, decided)
    })
}

/// The decisions of one request on changes to BACnet/SC ports, made ahead
/// of the write guard, and the gate that makes the changes. The request's
/// audit holds it and passes each write of the request through
/// [`commit`](Self::commit) under the guard.
pub(in crate::server) struct ScPortWrites {
    pub(super) gate: Arc<ScPortGate>,
    decided: Vec<Decided>,
    /// How many of the decisions the request's writes have used up. Only
    /// ever touched under the database write guard.
    taken: AtomicUsize,
}

impl ScPortWrites {
    pub(super) fn new(gate: &Arc<ScPortGate>, decided: Vec<Decided>) -> Self {
        Self {
            gate: Arc::clone(gate),
            decided,
            taken: AtomicUsize::new(0),
        }
    }

    /// Under the write guard, for each write of the request: judge the
    /// target again, as the database stands now, and make or refuse a
    /// change to a BACnet/SC port. `None` for any other write, which the
    /// object makes.
    ///
    /// A value the row can never hold is answered here, after the audit
    /// has seen the attempt. A NULL among those is refused as a change
    /// nobody decided on: answered as the wrong datatype it would be
    /// acknowledged as a write that leaves the property as it was
    /// (`relinquish::leaves_unchanged`), and no write to these rows is
    /// acknowledged without a decision.
    #[inline(never)]
    pub(in crate::server) fn commit(
        &self,
        db: &mut ObjectDatabase,
        write: WriteTarget<'_>,
        value: &PropertyValue,
    ) -> Option<Result<(), Error>> {
        match db.sc_port_change_kind(&write.oid, write.property, value) {
            Ok(Some(target)) => Some(self.change(db, write, value, target)),
            Ok(None) => None,
            Err(_) if relinquish::is_null_octets(write.value) => {
                // No command value to name: IDLE, what a relinquished
                // Command would read.
                let kind = ScPortChangeKind::Command(NetworkPortCommand::IDLE);
                Some(Err(self.gate.refuse_undecided(write.oid, kind)))
            }
            Err(error) => Some(Err(error)),
        }
    }

    /// Make the change this write is, under the write guard: with a
    /// token when the next decision made ahead is for exactly this change
    /// and allows it, and refused otherwise.
    fn change(
        &self,
        db: &mut ObjectDatabase,
        write: WriteTarget<'_>,
        value: &PropertyValue,
        target: ScPortTarget,
    ) -> Result<(), Error> {
        if target.hub_lent {
            self.gate.refuse_hub_lent(&target);
            return Err(Error::protocol(
                ErrorClass::PROPERTY,
                ErrorCode::WRITE_ACCESS_DENIED,
            ));
        }
        let (token, verdict) = self.token((write.oid, Some(write.property), target))?;
        db.apply_sc_port_change(token, &write.oid, write.property, value, verdict)
    }

    /// The token for the change `found`, under the write guard, when the
    /// next decision made ahead is for exactly this change and allows
    /// it, with the verdict made beside the decision; its refusal
    /// otherwise.
    pub(super) fn token(
        &self,
        (written, property, target): Recognised,
    ) -> Result<(ScPortChange<'_>, Option<ScPortVerdict>), Error> {
        let taken = self.taken.load(Ordering::Relaxed);
        let next = (self.decided.get(taken)).filter(|decided| {
            decided.written == written && decided.property == property && decided.target == target
        });
        let Some(decided) = next else {
            return Err(self.gate.refuse_undecided(target.port, target.kind));
        };
        self.taken.store(taken + 1, Ordering::Relaxed);
        if let Some(refusal) = decided.answer.refusal() {
            return Err(refusal);
        }
        let token = (self.gate.token(target.port, target.kind)).ok_or_else(denied)?;
        Ok((token, decided.verdict))
    }
}

/// An activation's refusal, with the port it is about when there is one.
pub(in crate::server) type Refused = (Option<ObjectIdentifier>, Error);

#[cfg(test)]
pub(in crate::server) mod test_pause {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::sync::Notify;

    /// A point a test can hold a request at.
    #[derive(Default)]
    pub(in crate::server) struct Pause {
        armed: AtomicBool,
        reached: Notify,
        resume: Notify,
    }

    impl Pause {
        pub(in crate::server) async fn wait(&self) {
            if self.armed.swap(false, Ordering::SeqCst) {
                self.reached.notify_one();
                self.resume.notified().await;
            }
        }

        /// Hold the next request that gets here; resolves once it has.
        pub(in crate::server) fn arm(&self) {
            self.armed.store(true, Ordering::SeqCst);
        }

        pub(in crate::server) async fn reached(&self) {
            self.reached.notified().await;
        }

        pub(in crate::server) fn resume(&self) {
            self.resume.notify_one();
        }
    }
}
