//! The BACnet/SC ports a database holds (#2852): the start's checks of a
//! database the application supplies, and the publication that lends each
//! port its link's view and, at claim 24 and later, creates its certificate
//! Files.
use super::*;
use crate::device_identity::{NetworkPortEntry, check_sc_link_ports, is_sc_type};
use crate::network_port::{CertificateFile, CertificateKind, NetworkPortObject};
use bacnet_types::MacAddr;
use bacnet_types::enums::PropertyIdentifier as P;
use bacnet_types::error::{Lifecycle, Refusal};
use bacnet_types::primitives::PropertyValue;
use bacnet_types::sc_port::ScPortStatus;

/// The PEM text of the certificates a BACnet/SC link presents and trusts,
/// for the Files its port names. Public material only: the operational
/// certificate, up to two issuers and a signing request, never a key.
#[doc(hidden)]
#[derive(Clone, Debug, Default)]
pub struct ScCertificatePems {
    /// The operational certificate, one PEM block.
    pub operational: Option<Vec<u8>>,
    /// The issuer certificates, one PEM block each.
    pub issuers: [Option<Vec<u8>>; 2],
    /// The certificate signing request, one PEM block.
    pub signing_request: Option<Vec<u8>>,
}

impl ScCertificatePems {
    /// The four, in [`ScCertificateFiles::instances`](crate::network_port::ScCertificateFiles::instances) order.
    fn by_kind(&self) -> [Option<&[u8]>; 4] {
        [
            self.operational.as_deref(),
            self.issuers[0].as_deref(),
            self.issuers[1].as_deref(),
            self.signing_request.as_deref(),
        ]
    }
}

impl ObjectDatabase {
    /// The built-in BACnet/SC port at `oid`, if that is what it holds.
    pub(super) fn builtin_sc_port(&self, oid: &ObjectIdentifier) -> Option<&NetworkPortObject> {
        NetworkPortObject::builtin_sc(self.objects.get(oid)?)
    }

    /// [`builtin_sc_port`](Self::builtin_sc_port), to change.
    pub(super) fn builtin_sc_port_mut(
        &mut self,
        oid: &ObjectIdentifier,
    ) -> Option<&mut NetworkPortObject> {
        self.objects
            .get_mut(oid)?
            .as_mut()
            .as_stored_any_mut(crate::traits::ObjectStorageAccess(()))
            .downcast_mut::<NetworkPortObject>()
            .filter(|port| port.is_sc_internal())
    }

    /// The identifiers of the built-in BACnet/SC ports held.
    pub(super) fn sc_port_oids(&self) -> Vec<ObjectIdentifier> {
        self.find_by_type(ObjectType::NETWORK_PORT)
            .into_iter()
            .filter(|oid| {
                self.objects.get(oid).is_some_and(|object| {
                    object
                        .as_stored_any(crate::traits::ObjectStorageAccess(()))
                        .downcast_ref::<NetworkPortObject>()
                        .is_some_and(NetworkPortObject::is_sc_internal)
                })
            })
            .collect()
    }

    /// Each Network Port held, as the identity entry that would declare it:
    /// its instance, its Network_Type and, for a BACnet/SC port, the VMAC
    /// it was built with, otherwise the MAC_Address it reads. Read through
    /// the trait, so an application's own Network Port type is judged as
    /// the bundled one is.
    fn declared_ports(&self) -> Vec<NetworkPortEntry> {
        self.find_by_type(ObjectType::NETWORK_PORT)
            .into_iter()
            .filter_map(|oid| declared_port(self.objects.get(&oid)?))
            .collect()
    }

    /// Whether the database holds a Network Port that reads as a BACnet/SC
    /// port (the rule of
    /// [`NetworkPortEntry::is_sc_port`](crate::device_identity::NetworkPortEntry::is_sc_port)),
    /// read now: each port's Network_Type, then, for a port of one of the
    /// two SC types only, its MAC (a built-in SC port's built VMAC, another
    /// port's MAC_Address).
    pub fn holds_sc_port(&self) -> bool {
        self.find_by_type(ObjectType::NETWORK_PORT)
            .iter()
            .any(|oid| self.objects.get(oid).is_some_and(reads_as_sc_port))
    }

    /// Tell each Device object held whether the database holds a BACnet/SC
    /// port, once `oid` came or went (an add, a removal, an adaptation or
    /// its refusal): it makes Device_UUID required (Table 12-13, footnote
    /// 21) beside the ports its identity declares (#2852). A Device is told
    /// through [`device_authority`](BACnetObject::device_authority),
    /// which a wrapper passes on. With a Device held, every Network Port's
    /// Network_Type is read here, at any claim; a port whose Network_Type
    /// changes later is not noticed until the next such change.
    pub(super) fn sc_port_membership_changed(&mut self, oid: ObjectIdentifier) {
        if !matches!(
            oid.object_type(),
            ObjectType::NETWORK_PORT | ObjectType::DEVICE
        ) {
            return;
        }
        // A port that comes in with a hub lent, after the clock reader was
        // bound, would otherwise wait for a publication it may never get.
        if oid.object_type() == ObjectType::NETWORK_PORT && self.clocks.clock.is_some() {
            self.lend_sc_clock_to(&oid);
        }
        // No Device, nothing to tell, and no port is read.
        let devices = self.find_by_type(ObjectType::DEVICE);
        if devices.is_empty() {
            return;
        }
        let held = self.holds_sc_port();
        for oid in devices {
            if let Some(mut device) =
                (self.objects.get_mut(&oid)).and_then(|object| object.device_authority())
            {
                device.set_sc_port_held_internal(held);
            }
        }
    }

    /// The start check of the database a device serves (#2852), the one
    /// an application supplies included. On or `beside_sc_link`, its
    /// Network Port objects are held to the rule the identity's entries
    /// are ([`check_sc_link_ports`](crate::device_identity::check_sc_link_ports)):
    /// a VIRTUAL port with a six-octet MAC is refused by name, and with
    /// `vmac` known, a BACnet/SC port built with another VMAC. On any
    /// link, a database holding a BACnet/SC port needs the identity's
    /// `device_uuid` to be set (Table 12-13, footnote 21).
    ///
    /// At claim 24 and later a BACnet/SC port is the bundled
    /// [`NetworkPortObject`], whose settings and certificate Files the
    /// server can change: an application's own Network Port type that reads
    /// as one is refused by name, and so is a database that holds none
    /// beside a BACnet/SC link.
    #[doc(hidden)]
    pub fn check_sc_ports_internal(
        &self,
        beside_sc_link: bool,
        vmac: Option<&[u8]>,
        device_uuid: [u8; 16],
    ) -> Result<(), Error> {
        let ports = self.declared_ports();
        if beside_sc_link {
            check_sc_link_ports(&ports, vmac).map_err(in_database)?;
        }
        if device_uuid == [0; 16]
            && let Some(port) = ports.iter().find(|port| port.is_sc_port())
        {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "the database holds Network Port {}, a BACnet/SC port, so the device needs \
                     a Device_UUID: give the identity the link's device UUID (with_device_uuid)",
                )
                .with_value(u64::from(port.instance)),
            ));
        }
        self.check_sc_ports_are_bundled(beside_sc_link)
    }

    /// The last rule of [`check_sc_ports_internal`](Self::check_sc_ports_internal).
    fn check_sc_ports_are_bundled(&self, beside_sc_link: bool) -> Result<(), Error> {
        if self.protocol_revision < ProtocolRevision::R24 {
            return Ok(());
        }
        let own_type = self.find_by_type(ObjectType::NETWORK_PORT).into_iter();
        let own_type = own_type
            .filter(|oid| self.builtin_sc_port(oid).is_none())
            .find(|oid| self.objects.get(oid).is_some_and(reads_as_sc_port));
        if let Some(oid) = own_type {
            return Err(Error::InvalidConfig(
                Refusal::new(
                    "Network Port {} reads as a BACnet/SC port and is the application's own \
                     type, whose settings and certificate Files the server can't change: at \
                     protocol revision 24 and later use NetworkPortObject::new_sc, or claim 23",
                )
                .with_value(u64::from(oid.instance_number())),
            ));
        }
        if beside_sc_link {
            let held = !self.sc_port_oids().is_empty();
            return crate::network_port::check_sc_link_has_port(self.protocol_revision, held);
        }
        Ok(())
    }

    /// Publish the BACnet/SC ports held, once their link has started: lend
    /// each `status`, the link's view (`None` for a link that lends none),
    /// and, at claim 24 and later, add its four certificate Files holding
    /// `pems`. A database with a clock
    /// ([`set_clock_reader`](Self::set_clock_reader)) lends the link that
    /// clock, to date its connection records with, and lends it again
    /// when a later reader is bound; with none nothing is lent, and their
    /// times read unspecified until one is bound. Taking the reader away
    /// afterwards takes the link's clock away too. A File replaces one a
    /// previous start added; an instance another object holds is refused,
    /// and so is one two ports name. A link whose device UUID is not
    /// `device_uuid`, the identity's, is refused too when both are set.
    /// Every File is checked as [`add`](Self::add) will take it before the
    /// first is changed, and nothing is lent before every check passes, so
    /// a refusal leaves the ports and the database as they were.
    #[doc(hidden)]
    pub fn publish_sc_ports_internal(
        &mut self,
        status: Option<Arc<dyn ScPortStatus>>,
        pems: &ScCertificatePems,
        device_uuid: [u8; 16],
    ) -> Result<(), Error> {
        let link_uuid = status
            .as_ref()
            .and_then(|status| status.settings())
            .map_or([0; 16], |settings| settings.device_uuid);
        if link_uuid != [0; 16] && device_uuid != [0; 16] && link_uuid != device_uuid {
            return Err(Error::invalid_config(
                "the identity's Device_UUID is not the device UUID its BACnet/SC link \
                 connects with",
            ));
        }
        let ports = self.sc_port_oids();
        let mut files: Vec<CertificateFile> = Vec::new();
        if self.protocol_revision >= ProtocolRevision::R24 {
            for oid in &ports {
                let object = self.objects.get(oid).expect("listed SC port");
                let name = object.object_name().to_string();
                let port = object
                    .as_stored_any(crate::traits::ObjectStorageAccess(()))
                    .downcast_ref::<NetworkPortObject>()
                    .and_then(NetworkPortObject::sc_profile_internal)
                    .expect("listed SC port");
                let instances = port.certificate_files.instances();
                for ((instance, kind), pem) in instances
                    .into_iter()
                    .zip(CertificateKind::ALL)
                    .zip(pems.by_kind())
                {
                    self.check_certificate_slot(oid, instance, &files)?;
                    let file = CertificateFile::new(instance, *oid, &name, kind, pem)?;
                    // As `add` will meet it: after the File a previous
                    // publication left there is taken out.
                    let over = (self.objects.get(&file.object_identifier()))
                        .is_some_and(crate::network_port::is_certificate_file);
                    self.check_addable_over(&file, over)?;
                    files.push(file);
                }
            }
        }
        for file in files {
            let replaced = self
                .objects
                .get(&file.object_identifier())
                .is_some_and(crate::network_port::is_certificate_file);
            if replaced {
                self.remove_certificate_file(&file.object_identifier());
            }
            self.add(Box::new(file))?;
        }
        // What the Files hold now is what is in effect.
        let [operational, first, second, _] = pems.by_kind().map(|pem| pem.unwrap_or(&[]).to_vec());
        let in_effect =
            bacnet_types::sc_port::ScPortCertificatePems::new(operational, [first, second]);
        for oid in &ports {
            if let Some(port) = self.builtin_sc_port_mut(oid) {
                port.lend_sc_status_internal(status.clone());
                port.sc_certificates_published(in_effect.clone());
            }
        }
        self.sc_ports_mark_shared();
        self.sc_certificate_files_follow_ports();
        if self.clocks.clock.is_some() {
            self.lend_sc_clock_internal();
        }
        Ok(())
    }

    /// Lend the clock reader the database is bound to now to the link of
    /// every BACnet/SC port published, which dates its connection records
    /// with it. It reads the reader alone, never the database, whose guard
    /// a request may hold while the link records an event. Run at
    /// publication and whenever a reader is bound, so a link follows one
    /// bound later (a device core lends a new copy of its clock after each
    /// time synchronization). With no reader, a clock that has no date is
    /// lent: the link's new records then read unspecified, as the
    /// database's own times do, until a reader is bound again. A publication with no reader does not come
    /// here, so that link keeps its events to date once one is bound.
    /// A hub lent to a port's declaration is lent the same clock, for the
    /// records it keeps of its connections and of the requests it refused;
    /// a port added with one after the reader was bound is lent it then.
    pub(super) fn lend_sc_clock_internal(&mut self) {
        for oid in self.sc_port_oids() {
            self.lend_sc_clock_to(&oid);
        }
    }

    /// [`lend_sc_clock_internal`](Self::lend_sc_clock_internal) for the
    /// port `oid`, if it is a BACnet/SC port.
    fn lend_sc_clock_to(&mut self, oid: &ObjectIdentifier) {
        let clock = self.clocks.clock.clone();
        let lent = || -> bacnet_types::sc_port::ScPortClock {
            let clock = clock.clone();
            Box::new(move |age| {
                let now = crate::clock::current_datetime(Some(clock.as_deref()?))?;
                crate::clock::datetime_before(now, age)
            })
        };
        let Some(port) = self.builtin_sc_port_mut(oid) else {
            return;
        };
        if let Some(status) = port.sc_status_internal() {
            status.lend_clock(lent());
        }
        if let Some(hub) = port.sc_hub_function_internal() {
            hub.status().lend_clock(lent());
        }
    }

    /// Refuse File `instance` for the port `port`: another object than a
    /// certificate File holds it, or a File already planned does.
    fn check_certificate_slot(
        &self,
        port: &ObjectIdentifier,
        instance: u32,
        planned: &[CertificateFile],
    ) -> Result<(), Error> {
        let oid = ObjectIdentifier::new_addressable(ObjectType::FILE, instance)?;
        let refused = |label: &'static str| {
            Err(Error::InvalidConfig(Refusal::new(label).with_values(
                port.instance_number().into(),
                instance.into(),
            )))
        };
        if planned.iter().any(|file| file.object_identifier() == oid) {
            return refused(
                "Network Port {} names File {} for a certificate, which another certificate \
                 of a BACnet/SC port names too",
            );
        }
        match self.objects.get(&oid) {
            Some(object) if !crate::network_port::is_certificate_file(object) => refused(
                "Network Port {} names File {} for a certificate, which the database holds as \
                 another object: name a free File instance in the port's ScCertificateFiles",
            ),
            _ => Ok(()),
        }
    }

    /// Take out the certificate File a previous publication added at `oid`,
    /// past the refusal that keeps it while the database is served.
    fn remove_certificate_file(&mut self, oid: &ObjectIdentifier) {
        self.take_out(oid);
    }

    /// Refuse a BACnet/SC port at revision 24 or later that comes in while
    /// the database is served (#2852). A start gives such a port its link,
    /// its certificate Files and its place among the ports that take
    /// changes, and checks that the device can back the claim; one added
    /// later would have none of it, and say it is a port like the others.
    pub(super) fn check_sc_port_addition(
        &self,
        object: &(dyn BACnetObject + 'static),
    ) -> Result<(), Error> {
        if object.object_identifier().object_type() == ObjectType::NETWORK_PORT
            && self.protocol_revision() >= ProtocolRevision::R24
            && self.is_served()
            && reads_as_sc_port(object)
        {
            return Err(Error::state(
                Lifecycle::AlreadyStarted,
                "a BACnet/SC port at protocol revision 24 or later goes into the database \
                 before the server that serves it starts: only a start gives it its \
                 certificates and lets peers change them",
            ));
        }
        Ok(())
    }

    /// OBJECT / OBJECT_DELETION_NOT_PERMITTED for a certificate File while
    /// the database is served: the port names it, and only a publication
    /// changes it.
    pub(super) fn check_certificate_file_membership(
        &self,
        oid: &ObjectIdentifier,
    ) -> Result<(), Error> {
        if oid.object_type() == ObjectType::FILE
            && self.is_served()
            && self
                .objects
                .get(oid)
                .is_some_and(crate::network_port::is_certificate_file)
        {
            return Err(Error::protocol(
                ErrorClass::OBJECT,
                ErrorCode::OBJECT_DELETION_NOT_PERMITTED,
            ));
        }
        Ok(())
    }
}

/// Whether `object`, a Network Port, reads as a BACnet/SC port: the rule of
/// [`NetworkPortEntry::is_sc_port`], with the MAC read only for a port of
/// one of the two SC types.
fn reads_as_sc_port(object: &(dyn BACnetObject + 'static)) -> bool {
    match object.read_property(P::NETWORK_TYPE, None) {
        Ok(PropertyValue::Enumerated(network_type)) if is_sc_type(network_type) => {
            port_entry(object, network_type).is_sc_port()
        }
        _ => false,
    }
}

/// `object`, a Network Port, as the identity entry that would declare it,
/// when it reads a Network_Type.
fn declared_port(object: &(dyn BACnetObject + 'static)) -> Option<NetworkPortEntry> {
    match object.read_property(P::NETWORK_TYPE, None) {
        Ok(PropertyValue::Enumerated(network_type)) => Some(port_entry(object, network_type)),
        _ => None,
    }
}

/// `object`, a Network Port of `network_type`, as the identity entry that
/// would declare it: its instance, `network_type` and, for a built-in
/// BACnet/SC port, the VMAC it was built with, otherwise the MAC_Address it
/// reads.
fn port_entry(object: &(dyn BACnetObject + 'static), network_type: u32) -> NetworkPortEntry {
    let builtin = object
        .as_stored_any(crate::traits::ObjectStorageAccess(()))
        .downcast_ref::<NetworkPortObject>()
        .filter(|port| port.is_sc_internal());
    let mac = match builtin {
        Some(port) => port.configured_mac_internal().clone(),
        None => match object.read_property(P::MAC_ADDRESS, None) {
            Ok(PropertyValue::OctetString(mac)) => MacAddr::from_slice(&mac),
            _ => MacAddr::new(),
        },
    };
    NetworkPortEntry {
        instance: object.object_identifier().instance_number(),
        // A built-in SC port reads SECURE_CONNECT at 24 and later, which is
        // one of the two SC types too.
        network_type,
        network_number: 0,
        mac,
        ip: [0; 4],
        ipv6: [0; 16],
        udp_port: 0,
        sc: None,
    }
}

/// A refusal of the identity rule for a port of the database, named as the
/// database's. Only with `std`, where a refusal's text can be built at run
/// time; without it the rule's own refusal stands.
fn in_database(error: Error) -> Error {
    match error {
        #[cfg(feature = "std")]
        Error::InvalidConfig(why) => {
            Error::InvalidConfig(Refusal::text(format!("the database's {why}")))
        }
        other => other,
    }
}

#[cfg(test)]
#[path = "sc_port_tests.rs"]
mod tests;
