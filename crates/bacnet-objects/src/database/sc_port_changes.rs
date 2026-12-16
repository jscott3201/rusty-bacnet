//! Changes to the BACnet/SC ports a database holds (#2852, design note
//! §6.4, §6.5 and §6.7): the one way in for a write to a port's
//! direct-connect settings or Command, for a write to one of its
//! certificate Files, and for the activation of what waits. Each takes an
//! [`ScPortChange`], whose rules
//! [`network_port::sc_change`](crate::network_port) gives.
use super::*;
use crate::network_port::{
    CertificateFile, NetworkPortObject, ScCertificateWrite, ScPortAtStart, ScPortChange,
    ScPortChangeKind, ScPortInForce, ScPortPending, ScPortPrepared, ScPortSnapshot, ScPortTarget,
    ScPortVerdict, as_certificate_file,
};
use bacnet_types::enums::PropertyIdentifier as P;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortReconnect, ScPortRefusal, ScPortSwap};

impl ObjectDatabase {
    /// Take the BACnet/SC ports held for the server that serves this
    /// database: the lease its change tokens borrow, or `None` when no
    /// such port is held. `activation` says whether the server can put a
    /// change into effect and keep it: it answers ReinitializeDevice and
    /// has storage for what it activates. Without it the ports' rows stay
    /// read-only, since a written value could never take effect, or not
    /// last past a restart.
    ///
    /// One owner at a time: while the lease given for any of the ports is
    /// alive this gives `None` and changes nothing, so nothing that holds
    /// the database (a handler, application code) can take the ports from
    /// the server that serves them and mint tokens of its own. A new
    /// owner takes them once the earlier lease is dropped.
    #[doc(hidden)]
    pub fn own_sc_ports_internal(&mut self, activation: bool) -> Option<Arc<()>> {
        let ports = self.sc_port_oids();
        let owned = |oid| (self.builtin_sc_port(oid)).is_some_and(|port| port.sc_owned());
        if ports.is_empty() || ports.iter().any(owned) {
            return None;
        }
        let owner = Arc::new(());
        for oid in ports {
            if let Some(port) = self.builtin_sc_port_mut(&oid) {
                port.own_sc_internal(&owner, activation);
            }
        }
        self.sc_certificate_files_follow_ports();
        Some(owner)
    }

    /// What a write of `value` to `property` of `oid` would change on a
    /// BACnet/SC port that takes the change now: a row of the port, or
    /// the File_Size of one of its certificate Files. `None` for anything
    /// else, which the object's own write answers. An error is the answer
    /// to a value such a port's row can never hold.
    #[doc(hidden)]
    pub fn sc_port_change_kind_internal(
        &self,
        oid: &ObjectIdentifier,
        property: P,
        value: &PropertyValue,
    ) -> Result<Option<ScPortTarget>, Error> {
        if oid.object_type() == ObjectType::FILE {
            let size = property == P::FILE_SIZE;
            return Ok(self.sc_certificate_file_internal(oid).filter(|_| size));
        }
        let Some(port) = self.builtin_sc_port(oid) else {
            return Ok(None);
        };
        let kind = port.sc_change_kind(property, value)?;
        Ok(kind.map(|kind| ScPortTarget {
            port: *oid,
            kind,
            hub_lent: false,
        }))
    }

    /// What a write to the File `file` would change: `Some` when it is
    /// the operational or an issuer certificate File of a BACnet/SC port
    /// that names it and takes changes now. `None` for any other object,
    /// the signing request's File included.
    #[doc(hidden)]
    pub fn sc_certificate_file_internal(&self, file: &ObjectIdentifier) -> Option<ScPortTarget> {
        let (port, kind) = self.certificate_file(file)?.named_by();
        self.builtin_sc_port(&port)?
            .sc_certificate_target(file, kind)
    }

    /// The File the BACnet/SC port `port` names for a certificate change
    /// of `kind` (the operational certificate, or an issuer's slot), as
    /// its declaration names it; `None` for any other kind or object.
    /// Whether a write to it can be made is
    /// [`sc_certificate_file_internal`](Self::sc_certificate_file_internal)'s
    /// to say.
    #[doc(hidden)]
    pub fn sc_certificate_file_of_internal(
        &self,
        port: &ObjectIdentifier,
        kind: ScPortChangeKind,
    ) -> Option<ObjectIdentifier> {
        let [operational, first, second, _] = (self.builtin_sc_port(port)?)
            .sc_profile_internal()?
            .certificate_files
            .instances();
        let instance = match kind {
            ScPortChangeKind::OperationalCertificate => operational,
            ScPortChangeKind::IssuerCertificate(1) => first,
            ScPortChangeKind::IssuerCertificate(2) => second,
            _ => return None,
        };
        ObjectIdentifier::new(ObjectType::FILE, instance).ok()
    }

    /// The certificate File of a BACnet/SC port at `oid`, if that is what
    /// the database holds there.
    fn certificate_file(&self, oid: &ObjectIdentifier) -> Option<&CertificateFile> {
        as_certificate_file(self.objects.get(oid)?)
    }

    /// What the three certificate Files of the BACnet/SC port `port` hold
    /// now; `None` unless all three are there.
    fn sc_certificate_pems(&self, port: &ObjectIdentifier) -> Option<ScPortCertificatePems> {
        let files = self.builtin_sc_port(port)?.sc_profile_internal()?;
        let [operational, first, second, _] = files.certificate_files.instances();
        let pem = |instance| {
            let oid = ObjectIdentifier::new(ObjectType::FILE, instance).ok()?;
            Some(self.certificate_file(&oid)?.pem().to_vec())
        };
        Some(ScPortCertificatePems::new(
            pem(operational)?,
            [pem(first)?, pem(second)?],
        ))
    }

    /// [`sc_certificate_pems`](Self::sc_certificate_pems) while something
    /// waits on `port`, which is when a link is asked about them.
    fn sc_waiting_pems(&self, port: &ObjectIdentifier) -> Option<ScPortCertificatePems> {
        let waits = (self.builtin_sc_port(port)).is_some_and(|port| port.sc_changes_pending());
        self.sc_certificate_pems(port).filter(|_| waits)
    }

    /// Make the change `change` allows: the write of `value` to `property`
    /// of `oid`. The target is judged again here, under the guard the
    /// caller holds: a token of another owner, or one that names another
    /// port, row or command value than this write touches, is refused with
    /// PROPERTY / WRITE_ACCESS_DENIED and changes nothing. A write of
    /// File_Size to a certificate File is
    /// [`apply_sc_certificate_write_internal`](Self::apply_sc_certificate_write_internal)'s.
    ///
    /// A write of VALIDATE_CHANGES to Command records `verdict`, the
    /// link's, made ahead of the guard on
    /// [`sc_port_copy_internal`](Self::sc_port_copy_internal)'s copy; the
    /// link is not asked here. Without one it is refused, and with one
    /// whose generation has moved since the copy it is refused with
    /// OBJECT / BUSY, recording nothing.
    #[doc(hidden)]
    pub fn apply_sc_port_change_internal(
        &mut self,
        change: ScPortChange<'_>,
        oid: &ObjectIdentifier,
        property: P,
        value: &PropertyValue,
        verdict: Option<ScPortVerdict>,
    ) -> Result<(), Error> {
        if oid.object_type() == ObjectType::FILE {
            return match (property, value) {
                (P::FILE_SIZE, PropertyValue::Unsigned(size)) => {
                    let write = ScCertificateWrite::Size(*size);
                    self.apply_sc_certificate_write_internal(change, oid, write)
                        .map(drop)
                }
                (P::FILE_SIZE, _) => Err(crate::common::invalid_data_type_error()),
                _ => Err(crate::common::write_access_denied_error()),
            };
        }
        let now = crate::clock::current_datetime(self.clocks.clock.as_deref());
        match self.builtin_sc_port_mut(oid) {
            Some(port) => port.apply_sc_change(change, property, value, now, verdict),
            None => Err(crate::common::write_access_denied_error()),
        }
    }

    /// Make the write `change` allows to `file`, a certificate File of a
    /// BACnet/SC port: the position written at, for a stream write. The
    /// target is judged again here, under the guard the caller holds. A
    /// token of another owner, or one that names another port or another
    /// File's kind than the port that names `file` and its kind, a port
    /// that takes no changes or lends a hub, and any object but such a
    /// File are refused, SERVICES / FILE_ACCESS_DENIED for a stream write
    /// and PROPERTY / WRITE_ACCESS_DENIED for a write of File_Size; then
    /// the File's own rules apply (a whole certificate, one PEM block,
    /// within 64 KiB). A refusal changes nothing: not the File, what
    /// waits on the port or its change generation.
    ///
    /// The File holds what was written. The port's copy in effect stays
    /// as it was until an activation, and its Changes_Pending follows
    /// whether the two differ.
    #[doc(hidden)]
    pub fn apply_sc_certificate_write_internal(
        &mut self,
        change: ScPortChange<'_>,
        file: &ObjectIdentifier,
        write: ScCertificateWrite<'_>,
    ) -> Result<u64, Error> {
        let named = self.certificate_file(file).map(CertificateFile::named_by);
        let allowed = named.and_then(|(port, kind)| {
            let generation =
                (self.builtin_sc_port(&port)?).sc_certificate_change(change, file, kind)?;
            Some((port, kind, generation))
        });
        let Some((port, kind, generation)) = allowed else {
            return Err(write.denied());
        };
        let held = self
            .certificate_file_mut(file)
            .ok_or_else(|| write.denied())?;
        let before = held.pem().len();
        let at = held.write(write)?;
        if matches!(write, ScCertificateWrite::Size(size) if size == before as u64) {
            // Nothing was written, so nothing moves on.
            return Ok(at);
        }
        let differs = (self.certificate_file(file).map(CertificateFile::pem))
            != (self.builtin_sc_port(&port)).and_then(|port| port.sc_activated_certificate(kind));
        if let Some(port) = self.builtin_sc_port_mut(&port) {
            port.sc_certificate_written(kind, differs, generation);
        }
        Ok(at)
    }

    /// [`certificate_file`](Self::certificate_file), to write to.
    fn certificate_file_mut(&mut self, oid: &ObjectIdentifier) -> Option<&mut CertificateFile> {
        if oid.object_type() != ObjectType::FILE {
            return None;
        }
        self.objects
            .get_mut(oid)?
            .as_mut()
            .as_stored_any_mut(crate::traits::ObjectStorageAccess(()))
            .downcast_mut()
    }

    /// Tell each BACnet/SC port whether another was lent the same link
    /// view, after a publication: such ports take no changes (one link
    /// runs on one set of values, and each port keeps its own).
    pub(super) fn sc_ports_mark_shared(&mut self) {
        let ports = self.sc_port_oids();
        let shared = |port: &ObjectIdentifier| {
            let held = self.builtin_sc_port(port)?;
            let others = ports.iter().filter(|other| *other != port);
            let mut others = others.filter_map(|other| self.builtin_sc_port(other));
            Some(others.any(|other| held.sc_status_shared_with(other)))
        };
        let marks: Vec<bool> = (ports.iter())
            .map(|port| shared(port).unwrap_or(true))
            .collect();
        for (port, shared) in ports.iter().zip(marks) {
            if shared {
                log_warn!(
                    object = %port,
                    "this BACnet/SC port shares its link with another port, so it takes \
                     no changes: its settings, Command and certificate Files are read-only"
                );
            }
            if let Some(held) = self.builtin_sc_port_mut(port) {
                held.set_sc_shared(shared);
            }
        }
    }

    /// The instances of the certificate Files a write can change, of
    /// every BACnet/SC port held: each port's operational and issuer
    /// certificate Files, as its declaration names them.
    #[doc(hidden)]
    pub fn sc_certificate_file_instances_internal(&self) -> Vec<u32> {
        let ports = self.sc_port_oids();
        let profiles = ports
            .iter()
            .filter_map(|port| self.builtin_sc_port(port)?.sc_profile_internal());
        profiles
            .flat_map(|profile| {
                let [operational, first, second, _] = profile.certificate_files.instances();
                [operational, first, second]
            })
            .collect()
    }

    /// Tell each certificate File of the BACnet/SC ports held whether a
    /// write to it can take effect now, which its Read_Only follows:
    /// after a publication, and once a server has taken the ports. It is
    /// a snapshot (a File can't see its port), while a write's target is
    /// judged as the port stands when the write is made; the two differ
    /// only if a link's `can_change` moves in between, and then the write
    /// is refused whatever Read_Only read.
    pub(super) fn sc_certificate_files_follow_ports(&mut self) {
        for port in self.sc_port_oids() {
            let Some(held) = self.builtin_sc_port(&port) else {
                continue;
            };
            let takes = held.sc_takes_changes();
            let Some(files) = held
                .sc_profile_internal()
                .map(|profile| profile.certificate_files)
            else {
                continue;
            };
            for instance in files.instances() {
                let named = ObjectIdentifier::new(ObjectType::FILE, instance)
                    .ok()
                    .and_then(|oid| self.certificate_file_mut(&oid))
                    .filter(|file| file.named_by().0 == port);
                if let Some(file) = named {
                    file.set_port_takes_changes(takes);
                }
            }
        }
    }

    /// The change generation of the BACnet/SC port `oid` now, whether or
    /// not values wait on it; `None` for anything else. An activation's
    /// check under the guard compares it with the one decided for.
    #[doc(hidden)]
    pub fn sc_port_generation_internal(&self, oid: &ObjectIdentifier) -> Option<u64> {
        self.builtin_sc_port(oid)?.sc_generation()
    }

    /// A copy of what waits on each BACnet/SC port, for an activation to
    /// decide on, check and prepare with no guard held; empty when nothing
    /// waits.
    #[doc(hidden)]
    pub fn sc_ports_pending_internal(&self) -> Vec<ScPortPending> {
        self.sc_port_oids()
            .iter()
            .filter_map(|oid| (self.builtin_sc_port(oid)?).sc_pending(self.sc_waiting_pems(oid)))
            .collect()
    }

    /// A copy of what waits on the BACnet/SC port `oid`, whether or not
    /// anything does, for a VALIDATE_CHANGES to have the link judge with
    /// no guard held ([`ScPortPending::validate`]); `None` unless `oid` is
    /// such a port and takes changes now.
    #[doc(hidden)]
    pub fn sc_port_copy_internal(&self, oid: &ObjectIdentifier) -> Option<ScPortPending> {
        self.builtin_sc_port(oid)?
            .sc_copy(self.sc_waiting_pems(oid))
    }

    /// What the storage of the BACnet/SC port `oid` is to hold for the
    /// values in effect now: the certificates in effect, and each
    /// direct-connect setting as the link runs it, each part with who gave
    /// it. For a port that lends its hub, certificates a change stored
    /// before stand in place of those in effect
    /// ([`sc_port_certificates_internal`](Self::sc_port_certificates_internal)).
    /// `None` for anything else.
    #[doc(hidden)]
    pub fn sc_port_snapshot_internal(&self, oid: &ObjectIdentifier) -> Option<ScPortSnapshot> {
        self.builtin_sc_port(oid)?.sc_snapshot()
    }

    /// The certificates in effect on the BACnet/SC port `oid`, whatever its
    /// storage is to hold; `None` for anything else.
    #[doc(hidden)]
    pub fn sc_port_certificates_internal(
        &self,
        oid: &ObjectIdentifier,
    ) -> Option<&ScPortCertificatePems> {
        self.builtin_sc_port(oid)?.sc_certificates()
    }

    /// Each BACnet/SC port held, as a server's start finds it, to load its
    /// storage for, check and probe with no guard held (`sc_start`), at the
    /// revision the database claims.
    #[doc(hidden)]
    pub fn sc_ports_at_start_internal(&self) -> Vec<ScPortAtStart> {
        (self.sc_port_oids().iter())
            .filter_map(|oid| (self.builtin_sc_port(oid)?).sc_at_start(self.protocol_revision))
            .collect()
    }

    /// Put `in_force` in force on the BACnet/SC port `change` names, as its
    /// server starts and before it is served: `swap`, what the link built
    /// from it ([`ScPortAtStart::restore`]), is made first; then what it
    /// runs becomes the copy in effect and the two direct-connect
    /// settings, and each of the port's certificate Files the database
    /// holds (claim 24 and later) holds its certificate, and the signing
    /// request's `signing_request`. All or none: a
    /// token that is not the port's owner's or does not name its
    /// [`Start`](crate::network_port::ScPortChangeKind::Start), a
    /// certificate a File can't hold, or a refused swap changes nothing.
    /// `expired`, the start's refusal of a date alone, is what the port's
    /// Command_Validation_Result reads until the next VALIDATE_CHANGES.
    /// The work on the link's connections comes back, for the start to
    /// run once nothing is held.
    #[doc(hidden)]
    pub fn start_sc_port_internal(
        &mut self,
        change: ScPortChange<'_>,
        in_force: &ScPortInForce,
        signing_request: &[u8],
        swap: Option<Box<dyn ScPortSwap>>,
        expired: Option<&ScPortRefusal>,
    ) -> Result<ScPortReconnect, Error> {
        let port = change.port();
        let instances = (self.builtin_sc_port(&port))
            .and_then(NetworkPortObject::sc_profile_internal)
            .map(|profile| profile.certificate_files.instances());
        let [first, second] = &in_force.running.issuer_certificates;
        let pems: [&[u8]; 4] = [
            &in_force.running.operational_certificate,
            first,
            second,
            signing_request,
        ];
        let mut files = Vec::new();
        for (instance, pem) in instances.into_iter().flatten().zip(pems) {
            let oid = ObjectIdentifier::new(ObjectType::FILE, instance)?;
            let Some(file) = self.certificate_file(&oid) else {
                continue;
            };
            if file.named_by().0 == port {
                file.check_in_force(pem)?;
                files.push((oid, pem));
            }
        }
        let now = crate::clock::current_datetime(self.clocks.clock.as_deref());
        let reconnect = match self.builtin_sc_port_mut(&port) {
            Some(held) => held.start_sc(change, in_force, swap, expired, now)?,
            None => return Err(crate::common::write_access_denied_error()),
        };
        for (oid, pem) in files {
            if let Some(file) = self.certificate_file_mut(&oid) {
                file.set_in_force(pem);
            }
        }
        Ok(reconnect)
    }

    /// Put into effect what the link prepared for the BACnet/SC port
    /// `change` names ([`ScPortPending::prepare`]), if the port's change
    /// generation is still the one the values were copied at and the
    /// values are still what waits. A generation that has moved, values
    /// that differ, a port that no longer takes changes, another owner's
    /// token or one for another port or kind is refused with SERVICES /
    /// SERVICE_REQUEST_DENIED; a link that refuses the swap with PROPERTY /
    /// INVALID_CONFIGURATION_DATA. Either way the values stay waiting and
    /// the link runs as it did. The work on the link's connections comes
    /// back, to run once the reply is out.
    ///
    /// An activation that changes the operational certificate puts the
    /// signing request prepared with it in the port's File. When none
    /// could be made the activation stands and the File keeps the request
    /// it holds, which is still one for the port's key, with the names of
    /// the certificate it was made for; that is logged at warn.
    #[doc(hidden)]
    pub fn activate_sc_port_changes_internal(
        &mut self,
        change: ScPortChange<'_>,
        mut prepared: ScPortPrepared,
    ) -> Result<ScPortReconnect, Error> {
        let port = prepared.port();
        let files = self.sc_waiting_pems(&port);
        let request = prepared.take_signing_request();
        let reconnect = match self.builtin_sc_port_mut(&port) {
            Some(port) => port.activate_sc_changes(change, prepared, files)?,
            None => {
                return Err(Error::protocol(
                    ErrorClass::SERVICES,
                    ErrorCode::SERVICE_REQUEST_DENIED,
                ));
            }
        };
        if let Some(request) = request {
            self.serve_signing_request(&port, request);
        }
        Ok(reconnect)
    }

    /// Hold `request` in the signing request File of the BACnet/SC port
    /// `port`, or keep what it holds and log why.
    fn serve_signing_request(
        &mut self,
        port: &ObjectIdentifier,
        request: Result<Vec<u8>, ScPortRefusal>,
    ) {
        let instance = (self.builtin_sc_port(port))
            .and_then(NetworkPortObject::sc_profile_internal)
            .map(|profile| profile.certificate_files.instances()[3]);
        let file = instance
            .and_then(|instance| ObjectIdentifier::new(ObjectType::FILE, instance).ok())
            .and_then(|oid| self.certificate_file_mut(&oid))
            .filter(|file| file.named_by().0 == *port);
        let Some(file) = file else {
            return;
        };
        let held = request
            .map_err(|refusal| String::from(refusal.details))
            .and_then(|pem| match file.check_in_force(&pem) {
                Ok(()) => Ok(pem),
                Err(error) => Err(error.to_string()),
            });
        match held {
            Ok(pem) => file.set_in_force(&pem),
            Err(why) => log_warn!(
                object = %port,
                why = ?why,
                "BACnet/SC port: the new operational certificate is in effect, but no \
                 certificate signing request could be made for it; the port's signing request \
                 File keeps the earlier one"
            ),
        }
    }
}

#[cfg(test)]
#[path = "sc_port_files_tests.rs"]
mod file_tests;
#[cfg(test)]
#[path = "sc_port_changes_tests.rs"]
mod tests;
