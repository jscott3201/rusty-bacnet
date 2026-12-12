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
//! The lease the tokens borrow is the one the database gave this server at
//! start. Objects, handlers and application code hold the database, never
//! the lease, so no write they make can carry a token.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use bacnet_device_core::write::{WriteCommitObserver, WriteTarget, gate_and_decode_write};
use bacnet_encoding::npdu::NpduAddress;
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{ScPortChange, ScPortChangeKind};
use bacnet_services::wpm::{WritePropertyMultipleCursor, WritePropertyMultipleEvent};
use bacnet_services::write_property::WritePropertyRequest;
use bacnet_transport::port::{TransportPort, TransportProvenance};
use bacnet_transport::warn_throttle::WarnThrottle;
use bacnet_transport::warn_throttled;
use bacnet_types::MacAddr;
use bacnet_types::enums::{ErrorClass, ErrorCode, ObjectType, PropertyIdentifier};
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
/// parameter is the object identifier, context tag 0, whose leading ten
/// bits are the type. Every WriteProperty makes this one comparison; only
/// a match goes on to [`decide_write`]. A request this misses is written
/// through the object, which refuses a BACnet/SC port's rows.
#[inline]
pub(in crate::server) fn names_network_port(service_request: &[u8]) -> bool {
    const TYPE: u16 = (ObjectType::NETWORK_PORT.to_raw() as u16) << 6;
    matches!(service_request, [0x0C, high, low, ..]
        if u16::from_be_bytes([*high, *low]) & 0xFFC0 == TYPE)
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

/// What `request`, a WriteProperty that names a Network Port, would change
/// on a BACnet/SC port, decided: `None` when the server holds no such
/// port, and no decision when the write is to anything else, which the
/// object answers. Called after `authorize_mutation` allowed the write.
///
/// Kept out of line and on the heap, so a WriteProperty to any other
/// object pays the comparison in [`names_network_port`] and nothing else.
#[inline(never)]
pub(in crate::server) fn decide_write<'a, T: TransportPort + 'static>(
    services: &'a RequestServices<T>,
    asker: Asker<'a>,
    service_request: &'a [u8],
) -> Pin<Box<dyn Future<Output = Option<Vec<Decided>>> + Send + 'a>> {
    Box::pin(async move {
        let gate = &services.sc_ports;
        if !gate.holds_ports() {
            return None;
        }
        let found = recognise_write(services, service_request).await;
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
        Some(decided)
    })
}

/// What a WriteProperty would change, judged under a read guard that is
/// gone before the policy is asked.
async fn recognise_write<T: TransportPort + 'static>(
    services: &RequestServices<T>,
    service_request: &[u8],
) -> Option<(ObjectIdentifier, PropertyIdentifier, ScPortChangeKind)> {
    let request = WritePropertyRequest::decode(service_request).ok()?;
    let db = services.db.read().await;
    recognise(
        &db,
        request.object_identifier,
        request.property_identifier,
        request.property_array_index,
        &request.property_value,
    )
}

/// The change a write would make to a BACnet/SC port that takes it now,
/// once it passes the checks its handler makes ahead of the object.
fn recognise(
    db: &ObjectDatabase,
    oid: ObjectIdentifier,
    property: PropertyIdentifier,
    index: Option<u32>,
    value: &[u8],
) -> Option<(ObjectIdentifier, PropertyIdentifier, ScPortChangeKind)> {
    let value = gate_and_decode_write(db.get(&oid)?, property, index, value).ok()?;
    let kind = db
        .sc_port_change_kind_internal(&oid, property, &value)
        .ok()??;
    Some((oid, property, kind))
}

/// [`decide_write`] for a WritePropertyMultiple: its attempts that would
/// change a BACnet/SC port, in wire order, each decided up to the first
/// the policy refuses. `limit` is how many leading attempts
/// `authorize_mutation` allowed, when it was asked ahead: the handler stops
/// at the next, so nothing past it is asked about.
#[inline(never)]
pub(in crate::server) fn decide_attempts<'a, T: TransportPort + 'static>(
    services: &'a RequestServices<T>,
    asker: Asker<'a>,
    service_request: &'a [u8],
    limit: Option<usize>,
) -> Pin<Box<dyn Future<Output = Vec<Decided>> + Send + 'a>> {
    Box::pin(async move {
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
                let Some(object) = db.get(&oid) else { break };
                let index = reference.property_array_index;
                // The handler stops at an attempt that fails these checks.
                let Ok(value) = gate_and_decode_write(object, property, index, &attempt.value)
                else {
                    break;
                };
                match db.sc_port_change_kind_internal(&oid, property, &value) {
                    Ok(Some(kind)) => found.push((oid, property, kind)),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
            found
        };
        let mut decided = Vec::with_capacity(found.len());
        for (port, property, kind) in found {
            let allowed = (services.sc_ports)
                .ask(&asker, port, kind, Vec::new(), None)
                .await;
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
        decided
    })
}

/// The write observer of a request that may change a BACnet/SC port: it
/// passes every call on to the request's own, and makes the changes that
/// were decided ahead, in the order they were decided.
pub(in crate::server) struct ScPortWrites<'a> {
    inner: &'a mut dyn WriteCommitObserver,
    gate: &'a ScPortGate,
    decided: &'a [Decided],
    taken: usize,
}

impl<'a> ScPortWrites<'a> {
    pub(in crate::server) fn new(
        inner: &'a mut dyn WriteCommitObserver,
        gate: &'a ScPortGate,
        decided: &'a [Decided],
    ) -> Self {
        Self {
            inner,
            gate,
            decided,
            taken: 0,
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

impl WriteCommitObserver for ScPortWrites<'_> {
    fn before(&mut self, db: &ObjectDatabase, write: WriteTarget<'_>) {
        self.inner.before(db, write);
    }

    fn commit_policy(
        &mut self,
        db: &mut ObjectDatabase,
        write: WriteTarget<'_>,
        value: &PropertyValue,
    ) -> Option<Result<(), Error>> {
        // The target is judged again here, as the database stands now.
        match db.sc_port_change_kind_internal(&write.oid, write.property, value) {
            Ok(Some(kind)) => Some(self.change(db, write, value, kind)),
            Ok(None) => self.inner.commit_policy(db, write, value),
            Err(error) => Some(Err(error)),
        }
    }

    fn committed(&mut self, db: &mut ObjectDatabase) {
        self.inner.committed(db);
    }

    fn failed(&mut self, db: &mut ObjectDatabase, error: &Error) {
        self.inner.failed(db, error);
    }

    fn applied(&mut self, db: &ObjectDatabase, oid: ObjectIdentifier) {
        self.inner.applied(db, oid);
    }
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
                debug!(port = %port.port, details = refusal.details, "BACnet/SC port check refused");
                return Err((Some(port.port), invalid()));
            }
        }
        #[cfg(test)]
        self.after_decision.wait().await;
        Ok(decided)
    }

    /// Under the write guard, before anything runs: every BACnet/SC port
    /// with values waiting must have an activation decided for the change
    /// generation it has now. One that has none (nothing waited at the
    /// first pass, or a write landed since) refuses the request, so a
    /// password alone activates nothing and restarts nothing.
    pub(in crate::server) fn check_decided(
        &self,
        db: &ObjectDatabase,
        decided: &[Activation],
    ) -> Result<(), Refused> {
        for port in db.sc_ports_pending_internal() {
            if !decided.contains(&(port.port, port.generation)) {
                let kind = ScPortChangeKind::Activate;
                return Err((Some(port.port), self.refuse_undecided(port.port, kind)));
            }
        }
        Ok(())
    }

    /// Put the decided activations into effect, each for its generation.
    pub(in crate::server) fn activate(
        &self,
        db: &mut ObjectDatabase,
        decided: &[Activation],
    ) -> Result<(), Refused> {
        for (port, generation) in decided {
            let refused = |error| (Some(*port), error);
            let token =
                (self.token(*port, ScPortChangeKind::Activate)).ok_or_else(|| refused(denied()))?;
            db.activate_sc_port_changes_internal(token, port, *generation)
                .map_err(refused)?;
            info!(
                port = port.instance_number(),
                "BACnet/SC port changes activated"
            );
        }
        Ok(())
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
