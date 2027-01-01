//! The registered B/IP or B/IPv6 Network Port and the BACnet/SC ports of a
//! served database: how a server or a node reserves, publishes, starts and
//! changes them (#2929).

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use bacnet_types::bip_port::{BipPortMode, IpMulticast};
use bacnet_types::enums::{NetworkPortCommand, PropertyIdentifier};
use bacnet_types::error::Error;
use bacnet_types::network_number::NetworkNumber;
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortReconnect, ScPortRefusal, ScPortStatus, ScPortSwap,
};

use super::sealed::Sealed;
use crate::database::sc_port::ScCertificatePems;
use crate::network_port::sc_change::{
    ScPortChange, ScPortPending, ScPortPrepared, ScPortTarget, ScPortVerdict,
};
use crate::network_port::{
    Bip6PortConfig, BipPortConfig, ScCertificateWrite, ScPortAtStart, ScPortChangeKind,
    ScPortInForce, ScPortSnapshot,
};

impl Sealed for crate::device_identity::DeviceIdentity {}

/// The one B/IP or B/IPv6 Network Port a server or a node registers for
/// the link it owns: reserved before the link binds, published once it
/// has, and read and changed while it is served. Only the bundled
/// [`NetworkPortObject`](crate::network_port::NetworkPortObject) can be
/// registered; an application's own Network Port type is served as any
/// other object is.
pub trait NetworkPorts: Sealed {
    /// The B/IP settings the built-in Network Port `oid` holds; `None` when
    /// `oid` is not one.
    fn configured_bip_port(&mut self, oid: &ObjectIdentifier) -> Option<BipPortConfig>;

    /// The B/IPv6 settings the built-in Network Port `oid` holds; `None`
    /// when `oid` is not one.
    fn configured_bip6_port(&mut self, oid: &ObjectIdentifier) -> Option<Bip6PortConfig>;

    /// Reserve the built-in B/IP Network Port `oid` (instance 1 to 255)
    /// before its link binds `ip` and `udp`, in any B/IP mode. The port's
    /// settings come back with the lease, which the link holds while it
    /// runs (`TransportPort::retain_network_port_lease` in
    /// `bacnet-transport`): one owner at a time, so a database whose lease
    /// is held refuses another reservation. A port whose address or UDP
    /// port differs from the link's is refused.
    fn reserve_bip_port(
        &mut self,
        oid: ObjectIdentifier,
        ip: [u8; 4],
        udp: u16,
    ) -> Result<(BipPortConfig, Arc<()>), Error>;

    /// [`reserve_bip_port`](Self::reserve_bip_port) for a B/IPv6 port.
    fn reserve_bip6_port(
        &mut self,
        oid: ObjectIdentifier,
        ip: [u8; 16],
        udp: u16,
    ) -> Result<(Bip6PortConfig, Arc<()>), Error>;

    /// Publish what the started B/IP link bound for the reserved port
    /// `oid`, under the database's write guard: its address and UDP port,
    /// the largest APDU it carries and its mode. In BBMD mode `mode`
    /// carries the started link's tables, which the port then reads live.
    /// A bind that differs from the reservation, a reservation whose owner
    /// has gone, and a second publication are refused.
    fn publish_bip_port(
        &mut self,
        oid: ObjectIdentifier,
        ip: [u8; 4],
        udp: u16,
        capacity: u32,
        mode: BipPortMode,
    ) -> Result<(), Error>;

    /// [`publish_bip_port`](Self::publish_bip_port) for a B/IPv6 link,
    /// which also gives the VMAC it uses and the multicast group it
    /// broadcasts to.
    #[allow(clippy::too_many_arguments)] // one bind, as the B/IP call takes it
    fn publish_bip6_port(
        &mut self,
        oid: ObjectIdentifier,
        ip: [u8; 16],
        udp: u16,
        vmac: [u8; 3],
        multicast: [u8; 16],
        capacity: u32,
        mode: BipPortMode,
    ) -> Result<(), Error>;

    /// The registered port, once published and while its owner holds the
    /// lease; never a port chosen by database order.
    fn registered_port(&self) -> Option<ObjectIdentifier>;

    /// The network number of the registered port `oid`, after applying
    /// `announcement`, the number and the configured-or-learned flag of a
    /// Network-Number-Is heard on the port (Clause 6.4.20); `None` when
    /// `oid` is not the registered port. The caller holds the database's
    /// write guard, so a read of Network_Number and its quality sees one
    /// pair.
    fn network_number(
        &mut self,
        oid: ObjectIdentifier,
        announcement: Option<(u16, u8)>,
    ) -> Option<NetworkNumber>;

    /// Say whether the owner of the registered port `oid` puts written
    /// values into effect, answering ReinitializeDevice ACTIVATE_CHANGES
    /// and WARMSTART. Until it does, the rows that wait for an activation
    /// refuse writes.
    fn set_network_port_activation(
        &mut self,
        oid: ObjectIdentifier,
        activation: bool,
    ) -> Result<(), Error>;

    /// Lend the registered B/IP port `oid` its owner's multicast group, as
    /// the owner reports it after start, or `None` for an owner that can't
    /// use multicast. The port then serves BACnet_IP_Multicast_Address
    /// (#941).
    fn set_network_port_multicast(
        &mut self,
        oid: ObjectIdentifier,
        multicast: Option<Arc<dyn IpMulticast>>,
    ) -> Result<(), Error>;

    /// The built-in B/IP and B/IPv6 ports with a Command row now, each with
    /// the values it carries out, for a PICS (#3014). A port has the row
    /// from protocol revision 24, while its rows take changes.
    fn network_port_commands(&self) -> Vec<(ObjectIdentifier, &'static [NetworkPortCommand])>;
}

/// The identity's entry for the registered Network Port, which an endpoint
/// checks against the database before the link binds and updates once it
/// has.
pub trait IdentityRegistration: Sealed {
    /// Check the identity's entry for the B/IP port `oid` against the
    /// database's `config`: address, UDP port and network number. An entry
    /// that is missing, of another type, or differs is refused.
    fn validate_registered_bip(
        &self,
        oid: ObjectIdentifier,
        config: &BipPortConfig,
    ) -> Result<(), Error>;

    /// Check the identity's entry for the B/IPv6 port `oid` against the
    /// database's `config`: address, UDP port and network number. The
    /// VMAC is not compared: both are placeholders that publication
    /// replaces with the VMAC the link uses, as the B/IP check leaves the
    /// derived MAC out.
    fn validate_registered_bip6(
        &self,
        oid: ObjectIdentifier,
        config: &Bip6PortConfig,
    ) -> Result<(), Error>;

    /// Record the started B/IP link's bound `address` in the entry for
    /// `oid`, which [`validate_registered_bip`](Self::validate_registered_bip)
    /// checked.
    ///
    /// # Panics
    ///
    /// When the identity has no entry for `oid`.
    fn publish_registered_bip(&mut self, oid: ObjectIdentifier, address: core::net::SocketAddrV4);

    /// Record the started B/IPv6 link's bound `address` and the VMAC it
    /// uses in the entry for `oid`, which
    /// [`validate_registered_bip6`](Self::validate_registered_bip6) checked.
    ///
    /// # Panics
    ///
    /// When the identity has no entry for `oid`.
    fn publish_registered_bip6(
        &mut self,
        oid: ObjectIdentifier,
        address: core::net::SocketAddrV6,
        vmac: [u8; 3],
    );
}

/// The start of a database's BACnet/SC ports: the check of the database a
/// device serves, and the publication that lends each port its link once
/// the link has started (#2852).
pub trait ScPortPublication: Sealed {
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
    /// [`NetworkPortObject`](crate::network_port::NetworkPortObject), whose
    /// settings and certificate Files the server can change: an
    /// application's own Network Port type that reads as one is refused by
    /// name, and so is a database that holds none beside a BACnet/SC link.
    fn check_sc_ports(
        &self,
        beside_sc_link: bool,
        vmac: Option<&[u8]>,
        device_uuid: [u8; 16],
    ) -> Result<(), Error>;

    /// Publish the BACnet/SC ports held, once their link has started: lend
    /// each `status`, the link's view (`None` for a link that lends none),
    /// and, at claim 24 and later, add its four certificate Files holding
    /// `pems`. A database with a clock
    /// ([`set_clock_reader`](crate::database::ObjectDatabase::set_clock_reader))
    /// lends the link that clock, to date its connection records with, and
    /// lends it again when a later reader is bound; with none nothing is
    /// lent, and their times read unspecified until one is bound. Taking
    /// the reader away afterwards takes the link's clock away too. A File
    /// replaces one a previous start added; an instance another object
    /// holds is refused, and so is one two ports name. A link whose device
    /// UUID is not `device_uuid`, the identity's, is refused too when both
    /// are set. Every File is checked as
    /// [`add`](crate::database::ObjectDatabase::add) will take it before
    /// the first is changed, and nothing is lent before every check passes,
    /// so a refusal leaves the ports and the database as they were.
    fn publish_sc_ports(
        &mut self,
        status: Option<Arc<dyn ScPortStatus>>,
        pems: &ScCertificatePems,
        device_uuid: [u8; 16],
    ) -> Result<(), Error>;
}

/// A server's start of the BACnet/SC ports it serves: what each one is,
/// and what it is to run before it is served (#2852).
pub trait ScPortStartup: Sealed {
    /// Each BACnet/SC port held, as a server's start finds it, to load its
    /// storage for, check and probe with no guard held, at the revision the
    /// database claims.
    fn sc_ports_at_start(&self) -> Vec<ScPortAtStart>;

    /// Put `in_force` in force on the BACnet/SC port `change` names, as its
    /// server starts and before it is served: `swap`, what the link built
    /// from it ([`ScPortAtStart::restore`]), is made first; then what it
    /// runs becomes the copy in effect and the two direct-connect
    /// settings, and each of the port's certificate Files the database
    /// holds (claim 24 and later) holds its certificate, and the signing
    /// request's `signing_request`. All or none: a token that is not the
    /// port's owner's or does not name its
    /// [`Start`](ScPortChangeKind::Start), a certificate a File can't hold,
    /// or a refused swap changes nothing. `expired`, the start's refusal of
    /// a date alone, is what the port's Command_Validation_Result reads
    /// until the next VALIDATE_CHANGES. The work on the link's connections
    /// comes back, for the start to run once nothing is held.
    fn start_sc_port(
        &mut self,
        change: ScPortChange<'_>,
        in_force: &ScPortInForce,
        signing_request: &[u8],
        swap: Option<Box<dyn ScPortSwap>>,
        expired: Option<&ScPortRefusal>,
    ) -> Result<ScPortReconnect, Error>;
}

/// Changes to a database's BACnet/SC ports: who may make them, what a
/// write would change, and the activation of what waits (#2852). Each
/// change takes an [`ScPortChange`] made with the lease
/// [`own_sc_ports`](Self::own_sc_ports) gave.
pub trait ScPortChangeSteps: Sealed {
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
    fn own_sc_ports(&mut self, activation: bool) -> Option<Arc<()>>;

    /// What a write of `value` to `property` of `oid` would change on a
    /// BACnet/SC port that takes the change now: a row of the port, or
    /// the File_Size of one of its certificate Files. `None` for anything
    /// else, which the object's own write answers. An error is the answer
    /// to a value such a port's row can never hold.
    fn sc_port_change_kind(
        &self,
        oid: &ObjectIdentifier,
        property: PropertyIdentifier,
        value: &PropertyValue,
    ) -> Result<Option<ScPortTarget>, Error>;

    /// Make the change `change` allows: the write of `value` to `property`
    /// of `oid`. The target is judged again here, under the guard the
    /// caller holds: a token of another owner, or one that names another
    /// port, row or command value than this write touches, is refused with
    /// PROPERTY / WRITE_ACCESS_DENIED and changes nothing. A write of
    /// File_Size to a certificate File is
    /// [`apply_sc_certificate_write`](ScCertificateFileSteps::apply_sc_certificate_write)'s.
    ///
    /// A write of VALIDATE_CHANGES to Command records `verdict`, the
    /// link's, made ahead of the guard on
    /// [`sc_port_copy`](Self::sc_port_copy)'s copy; the link is not asked
    /// here. Without one it is refused, and with one whose generation has
    /// moved since the copy it is refused with OBJECT / BUSY, recording
    /// nothing.
    fn apply_sc_port_change(
        &mut self,
        change: ScPortChange<'_>,
        oid: &ObjectIdentifier,
        property: PropertyIdentifier,
        value: &PropertyValue,
        verdict: Option<ScPortVerdict>,
    ) -> Result<(), Error>;

    /// A copy of what waits on each BACnet/SC port, for an activation to
    /// decide on, check and prepare with no guard held; empty when nothing
    /// waits.
    fn sc_ports_pending(&self) -> Vec<ScPortPending>;

    /// A copy of what waits on the BACnet/SC port `oid`, whether or not
    /// anything does, for a VALIDATE_CHANGES to have the link judge with
    /// no guard held ([`ScPortPending::validate`]); `None` unless `oid` is
    /// such a port and takes changes now.
    fn sc_port_copy(&self, oid: &ObjectIdentifier) -> Option<ScPortPending>;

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
    fn activate_sc_port_changes(
        &mut self,
        change: ScPortChange<'_>,
        prepared: ScPortPrepared,
    ) -> Result<ScPortReconnect, Error>;
}

/// Writes to the certificate Files of a database's BACnet/SC ports
/// (#2852): which Files a write can change, and the write itself.
pub trait ScCertificateFileSteps: Sealed {
    /// What a write to the File `file` would change: `Some` when it is
    /// the operational or an issuer certificate File of a BACnet/SC port
    /// that names it and takes changes now. `None` for any other object,
    /// the signing request's File included.
    fn sc_certificate_file(&self, file: &ObjectIdentifier) -> Option<ScPortTarget>;

    /// The File the BACnet/SC port `port` names for a certificate change
    /// of `kind` (the operational certificate, or an issuer's slot), as
    /// its declaration names it; `None` for any other kind or object.
    /// Whether a write to it can be made is
    /// [`sc_certificate_file`](Self::sc_certificate_file)'s to say.
    fn sc_certificate_file_of(
        &self,
        port: &ObjectIdentifier,
        kind: ScPortChangeKind,
    ) -> Option<ObjectIdentifier>;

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
    fn apply_sc_certificate_write(
        &mut self,
        change: ScPortChange<'_>,
        file: &ObjectIdentifier,
        write: ScCertificateWrite<'_>,
    ) -> Result<u64, Error>;

    /// The instances of the certificate Files a write can change, of
    /// every BACnet/SC port held: each port's operational and issuer
    /// certificate Files, as its declaration names them.
    fn sc_certificate_file_instances(&self) -> Vec<u32>;
}

/// What a database's BACnet/SC port holds now: its change generation, what
/// its storage is to keep, and the certificates in effect (#2852).
pub trait ScPortReads: Sealed {
    /// The change generation of the BACnet/SC port `oid` now, whether or
    /// not values wait on it; `None` for anything else. An activation's
    /// check under the guard compares it with the one decided for.
    fn sc_port_generation(&self, oid: &ObjectIdentifier) -> Option<u64>;

    /// What the storage of the BACnet/SC port `oid` is to hold for the
    /// values in effect now: the certificates in effect, and each
    /// direct-connect setting as the link runs it, each part with who gave
    /// it. For a port that lends its hub, certificates a change stored
    /// before stand in place of those in effect
    /// ([`sc_port_certificates`](Self::sc_port_certificates)). `None` for
    /// anything else.
    fn sc_port_snapshot(&self, oid: &ObjectIdentifier) -> Option<ScPortSnapshot>;

    /// The certificates in effect on the BACnet/SC port `oid`, whatever its
    /// storage is to hold; `None` for anything else.
    fn sc_port_certificates(&self, oid: &ObjectIdentifier) -> Option<&ScPortCertificatePems>;
}
