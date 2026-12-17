//! Changes to the BACnet/SC ports a database holds (#2852, design note
//! §6.4, §6.5 and §6.7): the one way in for a write to a port's
//! direct-connect settings or Command, for a write to one of its
//! certificate Files, and for the activation of what waits. Each takes an
//! [`ScPortChange`], whose rules
//! [`network_port::sc_change`](crate::network_port) gives.
use super::*;
use crate::host::{ScCertificateFileSteps, ScPortChangeSteps, ScPortReads, ScPortStartup};
use crate::network_port::{
    CertificateFile, NetworkPortObject, ScCertificateWrite, ScPortAtStart, ScPortChange,
    ScPortChangeKind, ScPortInForce, ScPortPending, ScPortPrepared, ScPortSnapshot, ScPortTarget,
    ScPortVerdict, as_certificate_file,
};
use bacnet_types::enums::PropertyIdentifier as P;
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortReconnect, ScPortRefusal, ScPortSwap};

impl ScPortChangeSteps for ObjectDatabase {
    fn own_sc_ports(&mut self, activation: bool) -> Option<Arc<()>> {
        let ports = self.sc_port_oids();
        let owned = |oid| (self.builtin_sc_port(oid)).is_some_and(|port| port.sc_owned());
        if ports.is_empty() || ports.iter().any(owned) {
            return None;
        }
        let owner = Arc::new(());
        for oid in ports {
            if let Some(port) = self.builtin_sc_port_mut(&oid) {
                port.own_sc(&owner, activation);
            }
        }
        self.sc_certificate_files_follow_ports();
        Some(owner)
    }

    fn sc_port_change_kind(
        &self,
        oid: &ObjectIdentifier,
        property: P,
        value: &PropertyValue,
    ) -> Result<Option<ScPortTarget>, Error> {
        if oid.object_type() == ObjectType::FILE {
            let size = property == P::FILE_SIZE;
            return Ok(self.sc_certificate_file(oid).filter(|_| size));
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

    fn apply_sc_port_change(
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
                    self.apply_sc_certificate_write(change, oid, write)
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

    fn sc_ports_pending(&self) -> Vec<ScPortPending> {
        self.sc_port_oids()
            .iter()
            .filter_map(|oid| (self.builtin_sc_port(oid)?).sc_pending(self.sc_waiting_pems(oid)))
            .collect()
    }

    fn sc_port_copy(&self, oid: &ObjectIdentifier) -> Option<ScPortPending> {
        self.builtin_sc_port(oid)?
            .sc_copy(self.sc_waiting_pems(oid))
    }

    fn activate_sc_port_changes(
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
}

impl ScCertificateFileSteps for ObjectDatabase {
    fn sc_certificate_file(&self, file: &ObjectIdentifier) -> Option<ScPortTarget> {
        let (port, kind) = self.certificate_file(file)?.named_by();
        self.builtin_sc_port(&port)?
            .sc_certificate_target(file, kind)
    }

    fn sc_certificate_file_of(
        &self,
        port: &ObjectIdentifier,
        kind: ScPortChangeKind,
    ) -> Option<ObjectIdentifier> {
        let [operational, first, second, _] = (self.builtin_sc_port(port)?)
            .sc_profile()?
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

    fn apply_sc_certificate_write(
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

    fn sc_certificate_file_instances(&self) -> Vec<u32> {
        let ports = self.sc_port_oids();
        let profiles = ports
            .iter()
            .filter_map(|port| self.builtin_sc_port(port)?.sc_profile());
        profiles
            .flat_map(|profile| {
                let [operational, first, second, _] = profile.certificate_files.instances();
                [operational, first, second]
            })
            .collect()
    }
}

impl ObjectDatabase {
    /// The certificate File of a BACnet/SC port at `oid`, if that is what
    /// the database holds there.
    fn certificate_file(&self, oid: &ObjectIdentifier) -> Option<&CertificateFile> {
        as_certificate_file(self.objects.get(oid)?)
    }

    /// What the three certificate Files of the BACnet/SC port `port` hold
    /// now; `None` unless all three are there.
    fn sc_certificate_pems(&self, port: &ObjectIdentifier) -> Option<ScPortCertificatePems> {
        let files = self.builtin_sc_port(port)?.sc_profile()?;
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
            let Some(files) = held.sc_profile().map(|profile| profile.certificate_files) else {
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
}

impl ScPortReads for ObjectDatabase {
    fn sc_port_generation(&self, oid: &ObjectIdentifier) -> Option<u64> {
        self.builtin_sc_port(oid)?.sc_generation()
    }

    fn sc_port_snapshot(&self, oid: &ObjectIdentifier) -> Option<ScPortSnapshot> {
        self.builtin_sc_port(oid)?.sc_snapshot()
    }

    fn sc_port_certificates(&self, oid: &ObjectIdentifier) -> Option<&ScPortCertificatePems> {
        self.builtin_sc_port(oid)?.sc_certificates()
    }
}

impl ScPortStartup for ObjectDatabase {
    fn sc_ports_at_start(&self) -> Vec<ScPortAtStart> {
        (self.sc_port_oids().iter())
            .filter_map(|oid| (self.builtin_sc_port(oid)?).sc_at_start(self.protocol_revision))
            .collect()
    }

    fn start_sc_port(
        &mut self,
        change: ScPortChange<'_>,
        in_force: &ScPortInForce,
        signing_request: &[u8],
        swap: Option<Box<dyn ScPortSwap>>,
        expired: Option<&ScPortRefusal>,
    ) -> Result<ScPortReconnect, Error> {
        let port = change.port();
        let instances = (self.builtin_sc_port(&port))
            .and_then(NetworkPortObject::sc_profile)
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
}

impl ObjectDatabase {
    /// Hold `request` in the signing request File of the BACnet/SC port
    /// `port`, or keep what it holds and log why.
    fn serve_signing_request(
        &mut self,
        port: &ObjectIdentifier,
        request: Result<Vec<u8>, ScPortRefusal>,
    ) {
        let instance = (self.builtin_sc_port(port))
            .and_then(NetworkPortObject::sc_profile)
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
