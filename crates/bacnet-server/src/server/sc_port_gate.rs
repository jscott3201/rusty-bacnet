//! The server's gate on changes to its BACnet/SC ports (#2852, design note
//! §6.3 to §6.5): it recognises a write that would change one, asks
//! [`ServerPolicy::authorize_sc_port_change`](crate::ServerPolicy::authorize_sc_port_change)
//! with no database guard held, and makes the change under the write guard
//! with a token only it can mint.
//!
//! Nothing here allows by default. With no policy, under
//! [`MutationPolicy::DenyAll`], or when the policy says no, the change is
//! refused with SERVICES / SERVICE_REQUEST_DENIED. A change the handler
//! reaches with no decision made for it (the port began to take changes
//! between the two passes, say) is refused the same way: asking then
//! would mean asking under the guard. A refusal is made at the target, as
//! the write's result, so an Audit Reporter records it as it records any
//! failed write.
//!
//! The decisions of a request ride on its audit
//! ([`WriteAudit`](super::audit_reporter::WriteAudit), [`ScPortWrites`]),
//! the one observer every write of the request passes under the guard:
//! its `commit_policy` judges each target again and makes or refuses the
//! change. A write that names no Network Port, on a server with such a
//! port or not, carries no decisions and pays one test of an empty slot.
//!
//! The lease the tokens borrow is the one the database gave this server at
//! start, and the database gives no second one while it is alive. Objects,
//! handlers and application code hold the database, never the lease, so no
//! write they make can carry a token.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bacnet_device_core::write::{WriteTarget, gate_and_decode_write, relinquish};
use bacnet_encoding::npdu::NpduAddress;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{ScPortChange, ScPortChangeKind};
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
use tracing::{debug, info};

use super::ServerConfig;
use super::request_services::RequestServices;
use super::requests::ask_policy;
use crate::mutation::{MutationPolicy, MutationTrust};
use crate::sc_port_change::{ScPortChangeContext, ScPortDecisionCounters, ScPortDecisions};

/// SERVICES / SERVICE_REQUEST_DENIED: nobody allowed the change.
fn denied() -> Error {
    Error::protocol(ErrorClass::SERVICES, ErrorCode::SERVICE_REQUEST_DENIED)
}

/// Whether a WriteProperty request names a Network Port object: its first
/// parameter is the object identifier, context tag 0 with four octets,
/// whose leading ten bits are the type. Every WriteProperty makes this one
/// comparison, of the request's first four octets as one word; only a
/// match goes on, out of line, to [`decide_write`]. A request this misses,
/// a malformed one included, is written through the object, which refuses
/// a BACnet/SC port's rows.
#[inline]
pub(in crate::server) fn names_network_port(service_request: &[u8]) -> bool {
    const WANTED: u32 = 0x0C00_0000 | (ObjectType::NETWORK_PORT.to_raw() << 14);
    service_request
        .first_chunk::<4>()
        .is_some_and(|head| u32::from_be_bytes(*head) & 0xFFFF_C000 == WANTED)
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
    port: ObjectIdentifier,
    property: PropertyIdentifier,
    kind: ScPortChangeKind,
    allowed: bool,
}

/// An activation the policy allowed: the port, and the change generation
/// the decision is for.
pub(in crate::server) type Activation = (ObjectIdentifier, u64);

/// The server's hold on its BACnet/SC ports: see the module.
#[derive(Default)]
pub(in crate::server) struct ScPortGate {
    /// The lease the database gave this server for its BACnet/SC ports;
    /// none when it holds no such port.
    owner: Option<Arc<()>>,
    decisions: ScPortDecisions,
    refusals: WarnThrottle,
    /// Holds a write between its ahead pass and the policy's question.
    #[cfg(test)]
    pub(in crate::server) after_recognition: test_pause::Pause,
    /// Holds a ReinitializeDevice between its ahead pass and its guard.
    #[cfg(test)]
    pub(in crate::server) after_ahead_pass: test_pause::Pause,
    /// Holds it once its activation is decided, ahead of its guard.
    #[cfg(test)]
    pub(in crate::server) after_decision: test_pause::Pause,
}

impl ScPortGate {
    /// The gate of a server that was given `owner` for its ports.
    pub(in crate::server) fn new(owner: Option<Arc<()>>) -> Self {
        Self {
            owner,
            ..Self::default()
        }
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
    /// without the value. No policy, and `DenyAll`, deny unasked.
    async fn ask(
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
        let allowed = match &asker.config.policy {
            Some(policy) if asker.config.mutation_policy == MutationPolicy::Permissive => {
                let ask = |policy: &dyn crate::ServerPolicy, context: &ScPortChangeContext| {
                    policy.authorize_sc_port_change(context)
                };
                ask_policy(policy, context.clone(), ask).await
            }
            _ => false,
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

    /// Refuse a change the handler reached with no decision made for it.
    fn refuse_undecided(&self, port: ObjectIdentifier, kind: ScPortChangeKind) -> Error {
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
    fn token(&self, port: ObjectIdentifier, kind: ScPortChangeKind) -> Option<ScPortChange<'_>> {
        let owner = self.owner.as_ref()?;
        Some(ScPortChange::new_internal(owner, port, kind))
    }
}

/// A change a write would make, as recognised under a read guard.
type Recognised = (ObjectIdentifier, PropertyIdentifier, ScPortChangeKind);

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
    if let Some((port, property, kind)) = found {
        let allowed = gate.ask(&asker, port, kind, Vec::new(), None).await;
        decided.push(Decided {
            port,
            property,
            kind,
            allowed,
        });
    }
    Some(ScPortWrites::new(gate, decided))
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
    let kind = db.sc_port_change_kind_internal(&oid, property, &value);
    Some((oid, property, kind.ok()??))
}

/// [`decide_write`] for a WritePropertyMultiple on a server that holds a
/// BACnet/SC port, boxed and out of line: its attempts that would change
/// such a port, in wire order, each decided up to the first the policy
/// refuses. `limit` is how many leading attempts `authorize_mutation`
/// allowed, when it was asked ahead: the handler stops at the next, so
/// nothing past it is asked about. A value a row can never hold needs no
/// decision, and the walk goes on past it.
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
                if let Ok(Some(kind)) = db.sc_port_change_kind_internal(&oid, property, &value) {
                    found.push((oid, property, kind));
                }
            }
            found
        };
        #[cfg(test)]
        gate.after_recognition.wait().await;
        let mut decided = Vec::with_capacity(found.len());
        for (port, property, kind) in found {
            let allowed = gate.ask(&asker, port, kind, Vec::new(), None).await;
            decided.push(Decided {
                port,
                property,
                kind,
                allowed,
            });
            if !allowed {
                break;
            }
        }
        ScPortWrites::new(gate, decided)
    })
}

/// The decisions of one request on changes to BACnet/SC ports, made ahead
/// of the write guard, and the gate that makes the changes. The request's
/// audit holds it and passes each write of the request through
/// [`commit`](Self::commit) under the guard.
pub(in crate::server) struct ScPortWrites {
    gate: Arc<ScPortGate>,
    decided: Vec<Decided>,
    taken: usize,
}

impl ScPortWrites {
    fn new(gate: &Arc<ScPortGate>, decided: Vec<Decided>) -> Self {
        Self {
            gate: Arc::clone(gate),
            decided,
            taken: 0,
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
        &mut self,
        db: &mut ObjectDatabase,
        write: WriteTarget<'_>,
        value: &PropertyValue,
    ) -> Option<Result<(), Error>> {
        match db.sc_port_change_kind_internal(&write.oid, write.property, value) {
            Ok(Some(kind)) => Some(self.change(db, write, value, kind)),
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

    /// Make the `kind` change this write is, under the write guard: with a
    /// token when the next decision made ahead is for exactly this change
    /// and allows it, and refused otherwise.
    fn change(
        &mut self,
        db: &mut ObjectDatabase,
        write: WriteTarget<'_>,
        value: &PropertyValue,
        kind: ScPortChangeKind,
    ) -> Result<(), Error> {
        let next = (self.decided.get(self.taken)).filter(|decided| {
            decided.port == write.oid && decided.property == write.property && decided.kind == kind
        });
        let Some(decided) = next else {
            return Err(self.gate.refuse_undecided(write.oid, kind));
        };
        self.taken += 1;
        if !decided.allowed {
            return Err(denied());
        }
        let token = self.gate.token(write.oid, kind).ok_or_else(denied)?;
        db.apply_sc_port_change_internal(token, &write.oid, write.property, value)
    }
}

/// Where a request's audit keeps its [`ScPortWrites`]: empty for nearly
/// every request, reads included, which all carry an audit.
///
/// Its drop is one test of the pointer, inline, with the release out of
/// line. Left to the compiler, the drop of the decisions and the gate's
/// reference joined the audit's own, which then stopped inlining into
/// every request's handler: 33 instructions on a ReadProperty
/// (`perf-counts`, #2852).
pub(in crate::server) struct ScPortSlot(Option<Box<ScPortWrites>>);

impl ScPortSlot {
    pub(in crate::server) const EMPTY: Self = Self(None);

    pub(in crate::server) fn fill(&mut self, writes: ScPortWrites) {
        self.0 = Some(Box::new(writes));
    }

    #[inline]
    pub(in crate::server) fn writes(&mut self) -> Option<&mut ScPortWrites> {
        self.0.as_deref_mut()
    }
}

impl Drop for ScPortSlot {
    #[inline]
    fn drop(&mut self) {
        if let Some(writes) = self.0.take() {
            release(writes);
        }
    }
}

/// Out of line, and not `#[cold]`: see the instruction-count lessons of
/// #2820.
#[inline(never)]
fn release(writes: Box<ScPortWrites>) {
    drop(writes);
}

/// An activation's refusal, with the port it is about when there is one.
pub(in crate::server) type Refused = (Option<ObjectIdentifier>, Error);

impl ScPortGate {
    /// The first pass of an activation (ReinitializeDevice ACTIVATE_CHANGES
    /// or WARMSTART, its password already checked): copy what waits on the
    /// BACnet/SC ports under a read guard, then, with no guard, ask the
    /// policy about each port's activation and have the link check the
    /// copy. Nothing waiting asks nothing. A refusal by the policy is
    /// SERVICES / SERVICE_REQUEST_DENIED; by the link, `invalid`.
    pub(in crate::server) async fn decide_activation(
        &self,
        db: &RwLock<ObjectDatabase>,
        asker: &Asker<'_>,
        invalid: fn() -> Error,
    ) -> Result<Vec<Activation>, Refused> {
        let pending = db.read().await.sc_ports_pending_internal();
        #[cfg(test)]
        self.after_ahead_pass.wait().await;
        let mut decided = Vec::with_capacity(pending.len());
        for port in &pending {
            let kind = ScPortChangeKind::Activate;
            let (waiting, generation) = (port.kinds.clone(), Some(port.generation));
            if !self.ask(asker, port.port, kind, waiting, generation).await {
                return Err((Some(port.port), denied()));
            }
            decided.push((port.port, port.generation));
        }
        for port in &pending {
            if let Err(refusal) = port.check() {
                debug!(port = %port.port, details = %refusal.details, "BACnet/SC port check refused");
                return Err((Some(port.port), invalid()));
            }
        }
        #[cfg(test)]
        self.after_decision.wait().await;
        Ok(decided)
    }

    /// Under the write guard, before anything runs: every activation
    /// decided must still be for the change generation its port has now,
    /// and every BACnet/SC port with values waiting must have one. A port
    /// whose generation moved since the first pass (a write landed, the
    /// values were written back, the link was published again) or that has
    /// no decision (nothing waited then) refuses the request here, ahead
    /// of the handler and of every other port's activation: a password
    /// alone activates nothing and restarts nothing, and a request that is
    /// refused for this puts nothing into effect.
    pub(in crate::server) fn check_decided(
        &self,
        db: &ObjectDatabase,
        decided: &[Activation],
    ) -> Result<(), Refused> {
        let kind = ScPortChangeKind::Activate;
        for (port, generation) in decided {
            if db.sc_port_generation_internal(port) != Some(*generation) {
                return Err((Some(*port), self.refuse_undecided(*port, kind)));
            }
        }
        for port in db.sc_ports_pending_internal() {
            if !decided.contains(&(port.port, port.generation)) {
                return Err((Some(port.port), self.refuse_undecided(port.port, kind)));
            }
        }
        Ok(())
    }

    /// Put the decided activations into effect, each for its generation,
    /// in order, stopping at the first the port or its link refuses: how
    /// many went into effect, and that refusal. The caller reports each.
    pub(in crate::server) fn activate(
        &self,
        db: &mut ObjectDatabase,
        decided: &[Activation],
    ) -> (usize, Result<(), Refused>) {
        for (done, (port, generation)) in decided.iter().enumerate() {
            let activated = match self.token(*port, ScPortChangeKind::Activate) {
                Some(token) => db.activate_sc_port_changes_internal(token, port, *generation),
                None => Err(denied()),
            };
            if let Err(error) = activated {
                return (done, Err((Some(*port), error)));
            }
            info!(
                port = port.instance_number(),
                "BACnet/SC port changes activated"
            );
        }
        (decided.len(), Ok(()))
    }
}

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
