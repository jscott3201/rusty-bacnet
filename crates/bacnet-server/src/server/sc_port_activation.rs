//! The activation of what waits on the server's BACnet/SC ports (#2852,
//! design note §6.5 and §6.6), for a ReinitializeDevice ACTIVATE_CHANGES
//! or WARMSTART whose password passed.
//!
//! **First pass, no guard held** ([`ScPortGate::stage_activation`]). What
//! waits is copied under a read guard. With no guard, the policy is asked
//! about each port's activation for the change generation copied, and the
//! link prepares each copy: its TLS library checks the certificates and
//! builds the configuration it would run on. The gate's turn is then
//! taken, the generations are checked again under a read guard, and each
//! port's storage is given what it is to hold once the values are in
//! effect, on the blocking pool. A save that fails refuses the request,
//! and storage goes back to the values in effect.
//!
//! **One hold of the write guard** (`reinitialize::guarded`). The
//! generation check, the B/IP check, the application's handler, the B/IP
//! activation and the swap of what each link prepared.
//!
//! **After the guard** ([`Staged::settle`]). Storage is put back in step
//! with the values in effect wherever a refusal after the save left it
//! ahead, before the reply goes out, and only then is the turn given up.
//! A reply never says an activation took while storage and the values in
//! effect differ.
//!
//! **What a stop part way leaves.** Storage leads the values in effect,
//! as the server's durable writes do (`bacnet_objects::durable`). A crash
//! (or a stop that drops the request) before the save leaves storage as it
//! was. After the save and before the swap, or after a refusal and before
//! the roll-back, storage holds the values this request saved: values its
//! link checked and prepared and the policy allowed for that generation,
//! which the requester was never told took. The next start runs them, as
//! after a roll-back save that fails (§6.5 accepts that worst case), and
//! a start checks stored values again before it runs them (§6.6). A crash
//! after the swap leaves storage and the values in effect alike.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{
    ScPortChangeKind, ScPortPersistence, ScPortPrepared, ScPortSnapshot,
};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::ScPortReconnect;
use bacnet_types::sync::MutexExt;
use tokio::sync::{MutexGuard, RwLock};
use tracing::{debug, info, warn};

use super::sc_port_gate::{Asker, Refused, ScPortGate, denied};

/// How long an activation's reconnect waits for its reply to be handed
/// off before it runs anyway (design note §6.5 step 6).
pub(in crate::server) const RECONNECT_FALLBACK: Duration = Duration::from_secs(2);

/// PROPERTY / INVALID_CONFIGURATION_DATA: what waits would not be taken
/// (Clause 16.4.1.3.1), as a B/IP port's check answers.
fn invalid() -> Error {
    Error::protocol(ErrorClass::PROPERTY, ErrorCode::INVALID_CONFIGURATION_DATA)
}

/// An activation's first pass: what each port's link prepared, what each
/// port's storage was given, and the gate's turn, held until
/// [`settle`](Self::settle).
pub(in crate::server) struct Staged<'a> {
    gate: &'a ScPortGate,
    /// What each link prepared, in the order the ports were copied; taken
    /// by the swaps.
    prepared: Vec<ScPortPrepared>,
    /// Each port saved, with what was saved.
    saved: Vec<(ObjectIdentifier, ScPortSnapshot)>,
    storage: Option<Arc<dyn ScPortPersistence>>,
    _turn: Option<MutexGuard<'a, ()>>,
}

impl<'a> Staged<'a> {
    /// Nothing to activate: nothing waited, or the request activates
    /// nothing.
    pub(in crate::server) fn none(gate: &'a ScPortGate) -> Self {
        Self {
            gate,
            prepared: Vec::new(),
            saved: Vec::new(),
            storage: None,
            _turn: None,
        }
    }

    /// With no guard held, once the request has been answered under its
    /// guard and before the reply goes out: put each port's storage back
    /// in step with the values in effect where they differ, as after a
    /// refusal that followed the save. A save that fails is logged at warn
    /// and counted; storage then holds values that passed the checks and
    /// the `Activate` decision, which the next start would run (§6.5).
    pub(in crate::server) async fn settle(self, db: &RwLock<ObjectDatabase>) {
        let Some(storage) = self.storage.as_ref().filter(|_| !self.saved.is_empty()) else {
            return;
        };
        let behind: Vec<(ObjectIdentifier, ScPortSnapshot)> = {
            let db = db.read().await;
            (self.saved.iter())
                .filter_map(|(port, saved)| {
                    let served = db.sc_port_snapshot_internal(port)?;
                    (served != *saved).then_some((*port, served))
                })
                .collect()
        };
        for (port, served) in behind {
            if let Err(error) = save(storage, port, served).await {
                self.gate.decisions.rollback_failed();
                warn!(
                    %port,
                    %error,
                    "BACnet/SC port storage could not be put back to the values in effect; \
                     the next start would run the refused activation's values"
                );
            }
        }
    }
}

/// Save `snapshot` for `port` on the blocking pool, as the server's other
/// storage calls run, with no guard held.
async fn save(
    storage: &Arc<dyn ScPortPersistence>,
    port: ObjectIdentifier,
    snapshot: ScPortSnapshot,
) -> Result<(), Error> {
    let storage = Arc::clone(storage);
    match tokio::task::spawn_blocking(move || storage.save(port, &snapshot)).await {
        Ok(saved) => saved,
        // It panicked: nothing says what it left.
        Err(_) => Err(Error::protocol(ErrorClass::SERVICES, ErrorCode::OTHER)),
    }
}

impl ScPortGate {
    /// The first pass of an activation, with no guard held: see the
    /// module. Nothing waiting asks nothing and saves nothing. A refusal by
    /// the policy is SERVICES / SERVICE_REQUEST_DENIED; by a link,
    /// PROPERTY / INVALID_CONFIGURATION_DATA; a generation that moved
    /// before the save is refused as undecided; a failed save is answered
    /// with the storage's error.
    pub(in crate::server) async fn stage_activation(
        &self,
        db: &RwLock<ObjectDatabase>,
        asker: &Asker<'_>,
        storage: Option<&Arc<dyn ScPortPersistence>>,
    ) -> Result<Staged<'_>, Refused> {
        let pending = db.read().await.sc_ports_pending_internal();
        #[cfg(test)]
        self.after_ahead_pass.wait().await;
        let mut staged = Staged::none(self);
        if pending.is_empty() {
            return Ok(staged);
        }
        let kind = ScPortChangeKind::Activate;
        for port in &pending {
            let (waiting, generation) = (port.kinds.clone(), Some(port.generation));
            if !self.ask(asker, port.port, kind, waiting, generation).await {
                return Err((Some(port.port), denied()));
            }
        }
        for port in &pending {
            match port.prepare() {
                Ok(prepared) => staged.prepared.push(prepared),
                Err(refusal) => {
                    debug!(port = %port.port, details = %refusal.details, "BACnet/SC port check refused");
                    return Err((Some(port.port), invalid()));
                }
            }
        }
        #[cfg(test)]
        self.after_decision.wait().await;
        // A port takes changes only with storage; refused all the same.
        let Some(storage) = storage else {
            return Err((
                Some(pending[0].port),
                self.refuse_undecided(pending[0].port, kind),
            ));
        };
        staged._turn = Some(self.turn.lock().await);
        staged.storage = Some(Arc::clone(storage));
        {
            // Under the turn no other activation saves; a generation that
            // moved since the copy is refused before anything is saved.
            let db = db.read().await;
            for prepared in &staged.prepared {
                let port = prepared.port();
                if db.sc_port_generation_internal(&port) != Some(prepared.generation()) {
                    return Err((Some(port), self.refuse_undecided(port, kind)));
                }
            }
        }
        for port in pending {
            let stored = port.stored().clone();
            staged.saved.push((port.port, stored.clone()));
            if let Err(error) = save(storage, port.port, stored).await {
                warn!(port = %port.port, %error, "BACnet/SC port activation refused: storage failed");
                // Storage goes back to the values in effect, the failed
                // port's included: a save that failed part way may have
                // left the new values behind.
                staged.prepared.clear();
                staged.settle(db).await;
                return Err((Some(port.port), error));
            }
        }
        #[cfg(test)]
        self.after_save.wait().await;
        Ok(staged)
    }

    /// Under the write guard, before anything runs: every activation
    /// staged must still be for the change generation its port has now,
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
        staged: &Staged<'_>,
    ) -> Result<(), Refused> {
        let kind = ScPortChangeKind::Activate;
        for prepared in &staged.prepared {
            let port = prepared.port();
            if db.sc_port_generation_internal(&port) != Some(prepared.generation()) {
                return Err((Some(port), self.refuse_undecided(port, kind)));
            }
        }
        // Each decision is for its port as it stands, so what is left to
        // ask is whether every port with values waiting has one.
        for port in db.sc_ports_pending_internal() {
            if !(staged.prepared.iter()).any(|prepared| prepared.port() == port.port) {
                return Err((Some(port.port), self.refuse_undecided(port.port, kind)));
            }
        }
        Ok(())
    }

    /// Under the write guard, swap in what each link prepared, in order,
    /// stopping at the first the port or its link refuses: the ports
    /// activated, each link's reconnect, and that refusal. The caller
    /// reports each port.
    pub(in crate::server) fn activate(
        &self,
        db: &mut ObjectDatabase,
        staged: &mut Staged<'_>,
        activated: &mut Vec<ObjectIdentifier>,
        reconnects: &mut Vec<ScPortReconnect>,
    ) -> Result<(), Refused> {
        for prepared in staged.prepared.drain(..) {
            let port = prepared.port();
            let reconnect = match self.token(port, ScPortChangeKind::Activate) {
                Some(token) => db.activate_sc_port_changes_internal(token, prepared),
                None => Err(denied()),
            };
            match reconnect {
                Ok(reconnect) => {
                    info!(
                        port = port.instance_number(),
                        "BACnet/SC port changes activated"
                    );
                    activated.push(port);
                    reconnects.push(reconnect);
                }
                Err(error) => return Err((Some(port), error)),
            }
        }
        Ok(())
    }
}

/// The reconnects of the links an activation swapped, run once: by the
/// request once its reply is handed off, or by a timer
/// [`RECONNECT_FALLBACK`] later, whichever comes first.
#[derive(Clone)]
pub(in crate::server) struct Reconnect(Arc<std::sync::Mutex<Vec<ScPortReconnect>>>);

impl Reconnect {
    /// None when no link was swapped. The timer starts here.
    pub(in crate::server) fn start(reconnects: Vec<ScPortReconnect>) -> Option<Self> {
        if reconnects.is_empty() {
            return None;
        }
        let once = Self(Arc::new(std::sync::Mutex::new(reconnects)));
        let late = once.clone();
        tokio::spawn(async move {
            tokio::time::sleep(RECONNECT_FALLBACK).await;
            late.run();
        });
        Some(once)
    }

    /// Run each reconnect not yet run, with no server lock held. A
    /// panicking one is logged and the rest still run.
    pub(in crate::server) fn run(&self) {
        let reconnects = std::mem::take(&mut *self.0.locked());
        for reconnect in reconnects {
            if catch_unwind(AssertUnwindSafe(|| reconnect.run())).is_err() {
                warn!("BACnet/SC port reconnect panicked");
            }
        }
    }
}

impl<T: bacnet_transport::port::TransportPort + 'static> super::ServerBuilder<T> {
    /// Give the server storage for what is activated on its BACnet/SC
    /// ports (#2852): see
    /// [`ServerConfig::sc_port_persistence`](super::ServerConfig::sc_port_persistence).
    pub fn sc_port_persistence(mut self, storage: Arc<dyn ScPortPersistence>) -> Self {
        self.config.sc_port_persistence = Some(storage);
        self
    }
}

#[cfg(feature = "sc-tls")]
impl super::ScServerBuilder {
    /// Give the server storage for what is activated on its BACnet/SC
    /// port (#2852): see
    /// [`ServerConfig::sc_port_persistence`](super::ServerConfig::sc_port_persistence).
    pub fn sc_port_persistence(mut self, storage: Arc<dyn ScPortPersistence>) -> Self {
        self.config.sc_port_persistence = Some(storage);
        self
    }
}
