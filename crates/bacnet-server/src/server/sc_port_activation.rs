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
//! activation and the swap of what each link prepared. Still under the
//! guard, each port saved and not swapped, refused or never reached, is
//! compared with the values in effect ([`Staged::left_ahead`]).
//!
//! **After the guard** ([`Staged::settle`]). The storage of each port so
//! found ahead is put back to the values in effect under the guard, before
//! the reply goes out, and only then is the turn given up. Nothing is read
//! after the guard, so a link published again meanwhile reaches storage
//! through none of this, and a port swapped is never saved again. A reply
//! never says an activation took while storage and the values in effect
//! differ.
//!
//! **Saves at stop.** A request aborted at stop leaves a save it began
//! running on the blocking pool; the server's stop waits for it, for at
//! most [`SAVES_WAIT_AT_STOP`] ([`Saves`]).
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
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::network_port::{
    ScPortChangeKind, ScPortPending, ScPortPersistence, ScPortPrepared, ScPortSnapshot,
};
use bacnet_types::enums::{ErrorClass, ErrorCode};
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::sc_port::ScPortReconnect;
use tokio::sync::{MutexGuard, Notify, RwLock};
use tracing::{info, warn};

use super::sc_port_gate::{Asker, Refused, ScPortGate, denied};

/// How long the reconnect of an activation's links, dropped unrun, waits
/// before it runs anyway (design note §6.5 step 6).
pub(in crate::server) const RECONNECT_FALLBACK: Duration = Duration::from_secs(2);

/// The longest a server's stop waits for the saves of activations still
/// running ([`Saves::wait_at_stop`]): the one 5 s mark stop has for
/// storage that holds it up.
pub(in crate::server) const SAVES_WAIT_AT_STOP: Duration = super::durable_writes::SLOW_SAVE_WARNING;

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
    /// The ports whose storage this activation may leave ahead of the
    /// values in effect. From the save, each port saved, with what it was
    /// given; a port goes as its swap puts those values into effect. Once
    /// [`left_ahead`](Self::left_ahead) has compared them under a guard,
    /// those whose values in effect differ, with those values, for
    /// [`settle`](Self::settle) to save. One field for both, so the
    /// request's future, part of every confirmed request's, keeps its size.
    unsettled: Vec<(ObjectIdentifier, ScPortSnapshot)>,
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
            unsettled: Vec::new(),
            storage: None,
            _turn: None,
        }
    }

    /// Under a guard, once nothing more goes into effect: keep each port
    /// saved and not swapped whose values in effect differ from what was
    /// saved, with those values. A port swapped is gone already, so its
    /// storage keeps what it activated.
    pub(in crate::server) fn left_ahead(&mut self, db: &ObjectDatabase) {
        self.unsettled
            .retain_mut(|(port, saved)| match db.sc_port_snapshot_internal(port) {
                Some(served) if served != *saved => {
                    *saved = served;
                    true
                }
                _ => false,
            });
    }

    /// With no guard held, once the request has been answered under its
    /// guard and before the reply goes out: save each port
    /// [`left_ahead`](Self::left_ahead) found, putting its storage back to
    /// the values in effect then. Nothing is read here. A save that fails
    /// is logged at warn and counted; storage then holds values that
    /// passed the checks and the `Activate` decision, which the next start
    /// would run (§6.5). The turn is given up at the end.
    pub(in crate::server) async fn settle(self) {
        let Self {
            gate,
            unsettled,
            storage,
            _turn: turn,
            ..
        } = self;
        let Some(storage) = storage else {
            return;
        };
        for (port, served) in unsettled {
            if let Err(error) = save(&gate.saves, &storage, port, served).await {
                gate.decisions.rollback_failed();
                warn!(
                    %port,
                    %error,
                    "BACnet/SC port storage could not be put back to the values in effect; \
                     the next start would run the refused activation's values"
                );
            }
        }
        drop(turn);
    }
}

/// Save `snapshot` for `port` on the blocking pool, as the server's other
/// storage calls run, with no guard held, counted in `saves` until it
/// ends: every BACnet/SC port save the server makes, its start's probe
/// included, comes through here.
pub(in crate::server) async fn save(
    saves: &Arc<Saves>,
    storage: &Arc<dyn ScPortPersistence>,
    port: ObjectIdentifier,
    snapshot: ScPortSnapshot,
) -> Result<(), Error> {
    let storage = Arc::clone(storage);
    let running = saves.start();
    let saved = tokio::task::spawn_blocking(move || {
        // Counted until the save ends, or the closure is dropped unrun.
        let _running = running;
        storage.save(port, &snapshot)
    });
    match saved.await {
        Ok(saved) => saved,
        // It panicked: nothing says what it left.
        Err(_) => Err(Error::protocol(ErrorClass::SERVICES, ErrorCode::OTHER)),
    }
}

/// The saves of the server's activations still running, each counted
/// from just before it is spawned until its closure ends or is dropped
/// unrun. A request aborted at stop leaves a save it began running on the
/// blocking pool, and a server started again in the same process would
/// then load the port's storage, or save to it, before that save lands.
/// So stop waits for the count to reach zero, as it waits for released
/// stages (#2495). A count, not the saves' join handles: the request
/// awaits its handle for the save's result, and a handle is awaited once.
#[derive(Default)]
pub(in crate::server) struct Saves {
    running: AtomicUsize,
    idle: Notify,
    /// Holds a stop that found a save counted, before it waits.
    #[cfg(test)]
    pub(in crate::server) at_stop: super::sc_port_gate::test_pause::Pause,
}

/// One save's place in the count.
struct Running(Arc<Saves>);

impl Saves {
    fn start(self: &Arc<Self>) -> Running {
        self.running.fetch_add(1, Ordering::AcqRel);
        Running(Arc::clone(self))
    }

    /// For a stop, once no request is left to begin a save: wait until
    /// every save begun has ended, for at most [`SAVES_WAIT_AT_STOP`].
    /// Storage that hangs past that is logged at warn and left behind: its
    /// save may land after stop returns. Holds no lock; a stop cancelled
    /// here waits again the next time. With no save counted it returns at
    /// once, arming no timer.
    pub(in crate::server) async fn wait_at_stop(&self) {
        if self.running.load(Ordering::Acquire) == 0 {
            return;
        }
        #[cfg(test)]
        self.at_stop.wait().await;
        let ended = async {
            loop {
                let idle = self.idle.notified();
                tokio::pin!(idle);
                // Enabled before the check, so a save that ends between
                // the two still wakes this.
                idle.as_mut().enable();
                if self.running.load(Ordering::Acquire) == 0 {
                    return;
                }
                idle.await;
            }
        };
        if tokio::time::timeout(SAVES_WAIT_AT_STOP, ended)
            .await
            .is_err()
        {
            warn!(
                running = self.running.load(Ordering::Acquire),
                waited_secs = SAVES_WAIT_AT_STOP.as_secs(),
                "stop() stopped waiting for BACnet/SC port storage: a save an aborted \
                 activation began is still running and may land after stop returns"
            );
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.0.running.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.0.idle.notify_waiters();
        }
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
        let kind = ScPortChangeKind::Activate;
        for port in &pending {
            let (waiting, generation) = (port.kinds.clone(), Some(port.generation));
            if !self.ask(asker, port.port, kind, waiting, generation).await {
                return Err((Some(port.port), denied()));
            }
        }
        self.stage(db, pending, storage).await
    }

    /// The rest of an activation's first pass, once each of `pending`'s
    /// activations is decided, by the policy or by the application's own
    /// call (`sc_port_api`): each link prepares its copy, the gate's turn
    /// is taken, the generations are checked again under a read guard,
    /// and each port's storage is given what it is to hold, through the
    /// one counted [`save`]. No guard is held but those reads.
    pub(in crate::server) async fn stage(
        &self,
        db: &RwLock<ObjectDatabase>,
        pending: Vec<ScPortPending>,
        storage: Option<&Arc<dyn ScPortPersistence>>,
    ) -> Result<Staged<'_>, Refused> {
        let mut staged = Staged::none(self);
        if pending.is_empty() {
            return Ok(staged);
        }
        let kind = ScPortChangeKind::Activate;
        for port in &pending {
            match port.prepare() {
                Ok(prepared) => staged.prepared.push(prepared),
                // The link's words are logged where it was asked.
                Err(_) => return Err((Some(port.port), invalid())),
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
            staged.unsettled.push((port.port, stored.clone()));
            if let Err(error) = save(&self.saves, storage, port.port, stored).await {
                warn!(port = %port.port, %error, "BACnet/SC port activation refused: storage failed");
                // Storage goes back to the values in effect, the failed
                // port's included: a save that failed part way may have
                // left the new values behind.
                staged.prepared.clear();
                staged.left_ahead(&*db.read().await);
                staged.settle().await;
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
        self.check_staged(db, staged)?;
        // Each decision is for its port as it stands, so what is left to
        // ask is whether every port with values waiting has one.
        for port in db.sc_ports_pending_internal() {
            if !(staged.prepared.iter()).any(|prepared| prepared.port() == port.port) {
                return Err((Some(port.port), self.refuse_undecided(port.port, kind)));
            }
        }
        Ok(())
    }

    /// Under the write guard: every activation staged must still be for
    /// the change generation its port has now, else it is refused as
    /// undecided. The application's own activation of one port asks only
    /// this (`sc_port_api`): it decides for that port and no other.
    pub(in crate::server) fn check_staged(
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
        Ok(())
    }

    /// Under the write guard, swap in what each link prepared, in order,
    /// stopping at the first the port or its link refuses: the ports
    /// activated, each with the digests of what is now in effect (taken
    /// once, for the log line here and the caller's Audit record), each
    /// link's reconnect, and that refusal. The caller reports each port.
    pub(in crate::server) fn activate(
        &self,
        db: &mut ObjectDatabase,
        staged: &mut Staged<'_>,
        activated: &mut Vec<Activated>,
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
                    // The line the Audit record's comment carries (§6.10).
                    let in_effect = in_effect_on(db, port);
                    info!(
                        port = port.instance_number(),
                        certificates = %in_effect,
                        "BACnet/SC port changes activated"
                    );
                    // Its storage holds what it now runs: never saved again.
                    staged.unsettled.retain(|(saved, _)| *saved != port);
                    activated.push((port, in_effect));
                    reconnects.push(reconnect);
                }
                Err(error) => return Err((Some(port), error)),
            }
        }
        Ok(())
    }
}

/// A port an activation put into effect, and the digests of what is in
/// effect on it now ([`in_effect_on`]).
pub(in crate::server) type Activated = (ObjectIdentifier, Box<str>);

/// The digests of each certificate in effect on `port`, read from its
/// copy in effect, for an activation's log line and Audit record (§6.10).
pub(in crate::server) fn in_effect_on(db: &ObjectDatabase, port: ObjectIdentifier) -> Box<str> {
    (db.sc_port_snapshot_internal(&port))
        .map(|in_force| super::sc_port_start::in_effect(&in_force).into_boxed_str())
        .unwrap_or_default()
}

/// The reconnects of the links an activation swapped, run once: by the
/// request once its reply is handed off, as its first after-reply hook,
/// or, dropped unrun (the reply was never handed off, or the request was
/// dropped), [`RECONNECT_FALLBACK`] after the drop. The request holds it
/// until its storage has settled and its reply is out of its hands, so no
/// link reconnects before the reply leaves.
///
/// The fallback runs on the runtime the activation ran on, whose handle
/// is taken when the reconnect is made, so a drop on a thread outside it
/// still waits the fallback out there. It never runs during that
/// runtime's shutdown: the runtime drops the task with the links it would
/// reconnect, and a drop once the runtime has shut down runs nothing.
pub(in crate::server) struct Reconnect {
    reconnects: Vec<ScPortReconnect>,
    /// The runtime the fallback runs on; none when the activation ran on
    /// no runtime, and the reconnects then run at the drop.
    runtime: Option<tokio::runtime::Handle>,
}

impl Reconnect {
    /// None when no link was swapped. Called on the activation's runtime.
    pub(in crate::server) fn new(reconnects: Vec<ScPortReconnect>) -> Option<Self> {
        (!reconnects.is_empty()).then(|| Self {
            reconnects,
            runtime: tokio::runtime::Handle::try_current().ok(),
        })
    }

    /// Run each reconnect, with no server lock held.
    pub(in crate::server) fn run(mut self) {
        run_each(std::mem::take(&mut self.reconnects));
    }
}

impl Drop for Reconnect {
    /// Dropped unrun: run the reconnects [`RECONNECT_FALLBACK`] later,
    /// from a task on the activation's runtime, or at once when it ran on
    /// none.
    fn drop(&mut self) {
        let reconnects = std::mem::take(&mut self.reconnects);
        if reconnects.is_empty() {
            return;
        }
        match &self.runtime {
            Some(runtime) => drop(runtime.spawn(async move {
                tokio::time::sleep(RECONNECT_FALLBACK).await;
                run_each(reconnects);
            })),
            None => run_each(reconnects),
        }
    }
}

/// Run each of `reconnects`; a panicking one is logged and the rest still
/// run.
fn run_each(reconnects: Vec<ScPortReconnect>) {
    for reconnect in reconnects {
        if catch_unwind(AssertUnwindSafe(|| reconnect.run())).is_err() {
            warn!("BACnet/SC port reconnect panicked");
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

    /// The storage [`sc_port_persistence`](Self::sc_port_persistence) gave,
    /// if any. An endpoint node given this builder reads its BACnet/SC
    /// port's stored set from it before its link opens
    /// ([`restore_sc_port_before_dial`](super::restore_sc_port_before_dial)),
    /// as the server's start reads it.
    pub fn sc_port_store(&self) -> Option<&Arc<dyn ScPortPersistence>> {
        self.config.sc_port_persistence.as_ref()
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
