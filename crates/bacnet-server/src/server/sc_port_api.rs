//! The application's own changes to its server's BACnet/SC ports (#2852,
//! design note §6.4's row for the port API): stage, validate and activate.
//!
//! **No second path.** The application owns the device, so no policy is
//! asked; everything else is a peer's request's. A staged value goes in
//! under the write guard through the request's own commit
//! ([`ScPortWrites`]), which judges the target again and makes the change
//! with the gate's token, or refuses it. Octets staged for a certificate
//! File are judged ahead of the guard as an AtomicWriteFile's are, by the
//! TLS library (`sc_port_files::unfit`). A validation is the link's
//! verdict on a copy made under a read guard, with no guard held, and is
//! recorded as a write of VALIDATE_CHANGES would record it. An activation
//! runs the first pass that follows a ReinitializeDevice's decision
//! ([`ScPortGate::stage`](super::sc_port_gate::ScPortGate::stage): the
//! link prepares, the gate's turn, the generation check, the one counted
//! save), then under the write guard the generation check, the swap, and
//! the roll-back of storage for a refusal; the links reconnect once
//! nothing is held.
//!
//! **Logged and audited** (design note §6.10). Each change is logged at
//! info; a stage or validation is recorded as the write it is, and an
//! activation as the GENERAL record a ReinitializeDevice's makes, each
//! from the local device.
//!
//! **Refused, not ignored** (#2886). A call is refused while the server's
//! start says no change can be activated on it (one rule,
//! `ServerConfig::sc_port_activation`), on an instance with no BACnet/SC
//! port, on a port that takes no changes, and for an activation with
//! nothing waiting.
//!
//! **Stop.** Each call runs as a task in the server's request task set,
//! so a caller that stops polling holds up no request (#2772), and once
//! stop has sealed the server a call is refused. Stop aborts a call's
//! task as it aborts a request, then waits for the saves it began; what
//! an activation stopped part way leaves is what a ReinitializeDevice's
//! leaves (`sc_port_activation`). A caller dropped part way leaves the
//! task to run to its end.

use std::future::Future;

use bacnet_device_core::write::local::{self, LocalChange, LocalCommandSource, Observed};
use bacnet_encoding::constructed::sc_port::decode_health;
use bacnet_objects::file::FileWriteStart;
use bacnet_objects::host::{ScCertificateFileSteps, ScPortChangeSteps, ScPortReads, ScPortTarget};
use bacnet_objects::network_port::ScPortChangeKind as Kind;
use bacnet_types::constructed::BACnetHealth;
use bacnet_types::enums::NetworkPortCommand;

use super::audit_reporter::{WriteAudit, small_value};
use super::notification_transactions::NotificationTransactions;
use super::sc_port_activation::Reconnect;
use super::sc_port_gate::{Answer, Decided, Refused, ScPortGate, ScPortWrites};
use super::*;
use crate::handlers::AtomicWriteObserver;
use crate::sc_port_change::{ScPortApiError, ScPortStage};

/// The application's hold on one of its server's BACnet/SC ports, from
/// [`BACnetServer::sc_port`]. It borrows the server and is `Copy`: each
/// call takes it by value.
pub struct ScPortControl<'a, T: TransportPort + 'static> {
    server: &'a BACnetServer<T>,
    instance: u32,
}

impl<T: TransportPort + 'static> BACnetServer<T> {
    /// The application's own changes to the BACnet/SC port `instance`
    /// (#2852, design note §6.4): stage a value, validate what waits, and
    /// activate it, through the gate a peer's request goes through, with
    /// no [`ServerPolicy`](crate::ServerPolicy) asked, since the
    /// application owns the device. Each call is logged and audited from
    /// the local device, and refused once [`stop`](Self::stop) has begun.
    ///
    /// Nothing is looked up here: each call refuses an instance with no
    /// BACnet/SC port.
    pub fn sc_port(&self, instance: u32) -> ScPortControl<'_, T> {
        ScPortControl {
            server: self,
            instance,
        }
    }
}

impl<T: TransportPort + 'static> Clone for ScPortControl<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T: TransportPort + 'static> Copy for ScPortControl<'_, T> {}

impl<T: TransportPort + 'static> ScPortControl<'_, T> {
    /// Stage `change`: it waits, as a peer's granted write waits, until
    /// [`activate`](Self::activate) or a ReinitializeDevice puts it into
    /// effect, and Changes_Pending reads TRUE meanwhile. Writing the value
    /// in effect back leaves nothing waiting.
    ///
    /// A certificate must be one PEM certificate block the TLS library
    /// parses, at most 64 KiB: anything else is refused as an
    /// AtomicWriteFile's would be. It replaces what the File holds (an
    /// empty one empties it), as a write of File_Size 0 and then the
    /// certificate, recorded as those two writes. A port that lends a hub
    /// takes no certificate ([`ScPortApiError::HubLent`]), and a direct
    /// connect setting the link was not built for is refused with
    /// PROPERTY / WRITE_ACCESS_DENIED.
    pub async fn stage(self, change: ScPortStage) -> Result<(), ScPortApiError> {
        self.run(move |call| call.stage(change)).await
    }

    /// Have the port's link judge what waits, changing nothing, as
    /// VALIDATE_CHANGES does: the TLS library's checks, by the system
    /// clock, with no guard held. The verdict becomes the port's
    /// Command_Validation_Result, which comes back: OBJECT / SUCCESS when
    /// the link would take what waits. A write that lands after the copy
    /// the link judged makes this OBJECT / BUSY, recording nothing.
    pub async fn validate(self) -> Result<BACnetHealth, ScPortApiError> {
        self.run(Call::validate).await
    }

    /// Put what waits on the port into effect, as a ReinitializeDevice
    /// ACTIVATE_CHANGES would, without its password, its policy and the
    /// application's handler: the link prepares what waits through its
    /// TLS library, storage is given it through the counted save, and the
    /// swap is made only for the very values prepared. A refusal leaves
    /// the values waiting and storage back in step with the values in
    /// effect, and the link's connections untouched; after a success the
    /// link reconnects. Nothing waiting is refused
    /// ([`ScPortApiError::NothingWaits`]).
    pub async fn activate(self) -> Result<(), ScPortApiError> {
        self.run(Call::activate).await
    }

    /// The saves that were to put a port's storage back in step with the
    /// values in effect after a refused activation, and failed, on any of
    /// the server's ports, by a peer's request or this API
    /// ([`ScPortDecisionCounters::storage_rollback_failures`](crate::sc_port_change::ScPortDecisionCounters::storage_rollback_failures)).
    pub fn storage_rollback_failures(self) -> u64 {
        self.server.sc_ports.counters().storage_rollback_failures
    }

    /// Run `work` as a task in the server's request task set, and wait
    /// for its answer. Refused once stop has sealed the server, or outside
    /// a Tokio runtime.
    async fn run<R, F, W>(self, work: W) -> Result<R, ScPortApiError>
    where
        R: Send + 'static,
        F: Future<Output = Result<R, ScPortApiError>> + Send + 'static,
        W: FnOnce(Call<T>) -> F + Send + 'static,
    {
        super::local_writes::local_runtime().map_err(ScPortApiError::Refused)?;
        let server = self.server;
        // Stop seals the broadcaster and closes the task set in one step,
        // under `&mut self`, so the closed set below refuses as well: this
        // is defence in depth, and where the call's network comes from.
        let network = server
            .active_network()
            .map_err(|_| ScPortApiError::Stopped)?;
        let instance = self.instance;
        let port = ObjectIdentifier::new(ObjectType::NETWORK_PORT, instance)
            .map_err(|_| ScPortApiError::UnknownPort { instance })?;
        let call = Call {
            db: Arc::clone(&server.db),
            gate: Arc::clone(&server.sc_ports),
            config: Arc::clone(&server.config),
            network: Arc::clone(network),
            transactions: Arc::clone(&server.notification_transactions),
            port,
        };
        let (answer, answered) = oneshot::channel();
        // A closed set (stop has begun) drops the task unrun.
        server.request_tasks.spawn(async move {
            let _ = answer.send(work(call).await);
        });
        match answered.await {
            Ok(answer) => answer,
            // Dropped unrun or aborted by stop.
            Err(_) if !server.broadcaster.is_open() => Err(ScPortApiError::Stopped),
            // The task panicked (a link's check, say): refused, as a save
            // that panics is (`sc_port_activation`).
            Err(_) => Err(refused(ErrorClass::SERVICES, ErrorCode::OTHER)),
        }
    }
}

/// What one call's task holds.
struct Call<T: TransportPort + 'static> {
    db: Arc<RwLock<ObjectDatabase>>,
    gate: Arc<ScPortGate>,
    config: Arc<ServerConfig>,
    network: Arc<NetworkLayer<T>>,
    transactions: Arc<NotificationTransactions>,
    port: ObjectIdentifier,
}

impl<T: TransportPort + 'static> Call<T> {
    fn instance(&self) -> u32 {
        self.port.instance_number()
    }

    /// The audit of the application's own changes: from the local
    /// device, with no invoke ID.
    fn audit(&self) -> WriteAudit<'_, T> {
        WriteAudit::local(&self.config, &self.network, &self.transactions)
    }

    /// Under a guard: the port is a BACnet/SC port, the server's start
    /// said changes can be activated, and the port takes them now.
    fn check(&self, db: &ObjectDatabase) -> Result<(), ScPortApiError> {
        let instance = self.instance();
        if db.sc_port_snapshot(&self.port).is_none() {
            return Err(ScPortApiError::UnknownPort { instance });
        }
        let activation = self.gate.activation();
        if !activation.activates() {
            return Err(ScPortApiError::ActivationOff(activation));
        }
        if db.sc_port_copy(&self.port).is_none() {
            return Err(ScPortApiError::TakesNoChanges { instance });
        }
        Ok(())
    }

    /// The change a write of `value` to the port's `property` would make,
    /// recognised under a read guard as a peer's write's is.
    fn row_target(
        &self,
        db: &ObjectDatabase,
        property: PropertyIdentifier,
        value: &PropertyValue,
    ) -> Result<ScPortTarget, ScPortApiError> {
        match db.sc_port_change_kind(&self.port, property, value) {
            Ok(Some(target)) => Ok(target),
            Ok(None) => Err(refused(
                ErrorClass::PROPERTY,
                ErrorCode::WRITE_ACCESS_DENIED,
            )),
            Err(error) => Err(ScPortApiError::Refused(error)),
        }
    }

    async fn stage(self, change: ScPortStage) -> Result<(), ScPortApiError> {
        let kind = change.kind();
        let (property, value, pem) = match change {
            ScPortStage::DirectInitiate(on) => {
                let property = PropertyIdentifier::SC_DIRECT_CONNECT_INITIATE_ENABLE;
                return self
                    .stage_row(kind, property, PropertyValue::Boolean(on))
                    .await;
            }
            ScPortStage::DirectAccept(on) => {
                let property = PropertyIdentifier::SC_DIRECT_CONNECT_ACCEPT_ENABLE;
                return self
                    .stage_row(kind, property, PropertyValue::Boolean(on))
                    .await;
            }
            ScPortStage::IssuerCertificate { slot, .. } if !matches!(slot, 1 | 2) => {
                // A port has two issuer slots.
                return Err(refused(ErrorClass::PROPERTY, ErrorCode::VALUE_OUT_OF_RANGE));
            }
            ScPortStage::OperationalCertificate(pem)
            | ScPortStage::IssuerCertificate { pem, .. } => (
                PropertyIdentifier::FILE_SIZE,
                PropertyValue::Unsigned(0),
                pem,
            ),
        };
        // Judged ahead of the guard, as an AtomicWriteFile's octets are:
        // the TLS library says whether they are one certificate, and so
        // one PEM block as the File takes it.
        let unfit = match pem.is_empty() {
            true => None,
            false => super::sc_port_files::unfit(&pem),
        };
        let (file, target) = {
            let db = self.db.read().await;
            self.check(&db)?;
            let file = db.sc_certificate_file_of(&self.port, kind);
            let file =
                file.ok_or_else(|| refused(ErrorClass::PROPERTY, ErrorCode::WRITE_ACCESS_DENIED))?;
            let instance = self.instance();
            let target = db
                .sc_certificate_file(&file)
                .ok_or(ScPortApiError::TakesNoChanges { instance })?;
            if target.hub_lent {
                self.gate.refuse_hub_lent(&target);
                return Err(ScPortApiError::HubLent { instance });
            }
            (file, target)
        };
        let decided = |property, answer| Decided {
            written: file,
            property,
            target,
            answer,
            verdict: None,
        };
        let decisions = match unfit {
            // Refused as a peer's write of these octets is: logged, and
            // audited as the failed write of the File's data, which stays.
            Some((answer, reason)) => {
                self.gate.refuse_unasked(&target, reason);
                vec![decided(None, answer)]
            }
            None => {
                self.gate.made_by_application(self.port, kind);
                let mut decisions = vec![decided(Some(property), Answer::Allowed)];
                if !pem.is_empty() {
                    decisions.push(decided(None, Answer::Allowed));
                }
                decisions
            }
        };
        let mut db = self.db.write().await;
        let mut audit = self.audit();
        audit.sc_port_writes(ScPortWrites::new(&self.gate, decisions));
        // File_Size 0 first, as a peer replacing a certificate writes it,
        // then the certificate, in this one hold of the guard. A data write
        // refused after File_Size 0 committed would leave the File empty
        // with a change waiting; it can't be reached today: both writes
        // are to the one target recognised above, both decisions are
        // Allowed, and the octets were measured and judged ahead, so the
        // File takes them once it is empty.
        //
        // No COV or event fanout follows, as it follows `write_local`:
        // neither a Network Port nor a certificate File takes a COV
        // subscription or reports events. A port that gains COV must
        // revisit this.
        if unfit.is_none() {
            write(&mut db, &mut audit, file, property, value)?;
        }
        if pem.is_empty() {
            return Ok(());
        }
        let written = audit
            .commit_stream(&mut db, file, FileWriteStart::At(0), &pem)
            .unwrap_or_else(|| Err(super::sc_port_gate::denied()))
            .map(drop);
        audit.completed(&mut db, file, &written);
        written.map_err(ScPortApiError::Refused)
    }

    /// Stage a direct connect setting: the write of `value` to `property`.
    async fn stage_row(
        self,
        kind: Kind,
        property: PropertyIdentifier,
        value: PropertyValue,
    ) -> Result<(), ScPortApiError> {
        let target = {
            let db = self.db.read().await;
            self.check(&db)?;
            self.row_target(&db, property, &value)?
        };
        self.gate.made_by_application(self.port, kind);
        let decided = Decided {
            written: self.port,
            property: Some(property),
            target,
            answer: Answer::Allowed,
            verdict: None,
        };
        let mut db = self.db.write().await;
        let mut audit = self.audit();
        audit.sc_port_writes(ScPortWrites::new(&self.gate, vec![decided]));
        write(&mut db, &mut audit, self.port, property, value)
    }

    async fn validate(self) -> Result<BACnetHealth, ScPortApiError> {
        let property = PropertyIdentifier::COMMAND;
        let value = PropertyValue::Enumerated(NetworkPortCommand::VALIDATE_CHANGES.to_raw());
        let (target, copy) = {
            let db = self.db.read().await;
            self.check(&db)?;
            let target = self.row_target(&db, property, &value)?;
            let instance = self.instance();
            let copy = db.sc_port_copy(&self.port);
            (
                target,
                copy.ok_or(ScPortApiError::TakesNoChanges { instance })?,
            )
        };
        // The TLS library's work, with no guard held (§6.14).
        let verdict = copy.validate();
        self.gate.made_by_application(self.port, target.kind);
        let decided = Decided {
            written: self.port,
            property: Some(property),
            target,
            answer: Answer::Allowed,
            verdict: Some(verdict),
        };
        let mut db = self.db.write().await;
        let mut audit = self.audit();
        audit.sc_port_writes(ScPortWrites::new(&self.gate, vec![decided]));
        write(&mut db, &mut audit, self.port, property, value)?;
        let result = PropertyIdentifier::COMMAND_VALIDATION_RESULT;
        let read = db
            .get(&self.port)
            .map(|port| port.read_property(result, None));
        match read {
            Some(Ok(PropertyValue::ApplicationData(octets))) => decode_health(&octets, 0)
                .map(|(health, _)| health)
                .map_err(ScPortApiError::Refused),
            Some(Err(error)) => Err(ScPortApiError::Refused(error)),
            _ => Err(ScPortApiError::TakesNoChanges {
                instance: self.instance(),
            }),
        }
    }

    async fn activate(self) -> Result<(), ScPortApiError> {
        let pending = {
            let db = self.db.read().await;
            self.check(&db)?;
            let mut pending = db.sc_ports_pending();
            pending.retain(|pending| pending.port == self.port);
            pending
        };
        if pending.is_empty() {
            let instance = self.instance();
            return Err(ScPortApiError::NothingWaits { instance });
        }
        self.gate.made_by_application(self.port, Kind::Activate);
        let storage = self.config.sc_port_persistence.as_ref();
        let staged = self.gate.stage(&self.db, pending, storage).await;
        let mut reconnects = Vec::new();
        let (outcome, staged) = {
            let mut db = self.db.write().await;
            let mut audit = self.audit();
            let mut activated = Vec::new();
            let (run, staged) = match staged {
                Ok(mut staged) => {
                    let run = (self.gate.check_staged(&db, &staged)).and_then(|()| {
                        let gate = &self.gate;
                        gate.activate(&mut db, &mut staged, &mut activated, &mut reconnects)
                    });
                    (run, Some(staged))
                }
                Err(refused) => (Err(refused), None),
            };
            for (port, in_effect) in &activated {
                audit.sc_port_activation(&mut db, *port, &Ok(()), Some(in_effect));
            }
            let outcome = run.map_err(|refusal| record(&mut audit, &mut db, self.port, refusal));
            let staged = staged.map(|mut staged| {
                // Under the guard: what a refusal left ahead in storage.
                staged.left_ahead(&db);
                staged
            });
            (outcome, staged)
        };
        if let Some(staged) = staged {
            staged.settle().await;
        }
        if let Some(reconnect) = Reconnect::new(reconnects) {
            reconnect.run();
        }
        outcome.map_err(ScPortApiError::Refused)
    }
}

/// Write `value` to `property` of `oid` under `db`'s guard as a local
/// write is made, with `audit`, which holds the decisions, as its
/// observer: the decisions' commit makes the change with the gate's token
/// or refuses it, and the audit records it.
fn write<T: TransportPort + 'static>(
    db: &mut ObjectDatabase,
    audit: &mut WriteAudit<'_, T>,
    oid: ObjectIdentifier,
    property: PropertyIdentifier,
    value: PropertyValue,
) -> Result<(), ScPortApiError> {
    let octets = small_value(&value).unwrap_or_default();
    let change = LocalChange::Property {
        property,
        array_index: None,
        value,
        priority: None,
        source: LocalCommandSource::ServerDevice,
    };
    let observed = Observed {
        observer: audit,
        octets: &octets,
    };
    local::apply(db, oid, change, Some(observed))
        .map(drop)
        .map_err(ScPortApiError::Refused)
}

/// Record an activation's refusal on the port it is about, as a
/// ReinitializeDevice's is recorded, or on `called`, the port the call
/// named, when the refusal names none; the refusal comes back.
fn record<T: TransportPort + 'static>(
    audit: &mut WriteAudit<'_, T>,
    db: &mut ObjectDatabase,
    called: ObjectIdentifier,
    (port, error): Refused,
) -> Error {
    let refused = Err(error);
    audit.sc_port_activation(db, port.unwrap_or(called), &refused, None);
    match refused {
        Err(error) => error,
        Ok(()) => unreachable!("a refusal"),
    }
}

fn refused(class: ErrorClass, code: ErrorCode) -> ScPortApiError {
    ScPortApiError::Refused(Error::protocol(class, code))
}
