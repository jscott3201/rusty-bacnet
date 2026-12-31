//! Configured Network Port declarations, independent of a running transport.
use crate::network_port::{
    Bip6PortConfig, BipPortConfig, NetworkPortObject, SC_PROPRIETARY_NETWORK_TYPE, ScPortProfile,
};
use bacnet_types::{
    MacAddr,
    enums::NetworkType,
    error::{Error, Refusal},
};
use core::net::{Ipv4Addr, Ipv6Addr};

/// One configured Network-Port entry (see module docs for the profile boundary).
///
/// Provenance: population-rule coverage is Loopback-only except the B/IP +
/// SC entries exercised in the RB-16 real-transport proofs. Field layout
/// follows Clause 12.56; see the module docs for per-transport semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkPortEntry {
    /// Network-Port object instance (caller-stable; B/IP=1, SC=2 by convention
    /// on a device that does not route). On a router it is the port's Port ID,
    /// not its network number (Clause 12.56.1).
    pub instance: u32,
    /// Clause 12.56 Network_Type as declared: IPV4 (5) for B/IP, IPV6 (9)
    /// for B/IPv6, ETHERNET (0), VIRTUAL (7, a virtual network, as this
    /// stack's loopback ports are), and for a BACnet/SC
    /// port [`SC_PROPRIETARY_NETWORK_TYPE`] (64, what [`sc`](Self::sc)
    /// gives) or SECURE_CONNECT (11). An SC port's object reads 64 below
    /// claim 24 and SECURE_CONNECT from 24, whichever of the two the entry
    /// holds (#2852).
    pub network_type: u32,
    /// BACnet network number for this port.
    pub network_number: u32,
    /// Port MAC (B/IP 6-byte IP+port, B/IPv6 3-byte VMAC, SC 6-byte VMAC,
    /// loopback MAC). B/IP admission rejects a MAC inconsistent with the
    /// configured IP/UDP.
    pub mac: MacAddr,
    /// IPv4 octets for B/IP; zeros otherwise.
    pub ip: [u8; 4],
    /// IPv6 octets for B/IPv6; zeros otherwise.
    pub ipv6: [u8; 16],
    /// UDP port for B/IP and B/IPv6; 0 for SC/loopback.
    pub udp_port: u16,
    /// What a BACnet/SC port declares beyond its link: its certificate File
    /// instances. [`sc`](Self::sc) gives the default; `None` on an SC entry
    /// means the default too. Any other entry must leave it `None`.
    pub sc: Option<ScPortProfile>,
}

impl NetworkPortEntry {
    /// B/IP entry with the configured IP/UDP port (possibly unbound).
    ///
    /// Derives the 6-byte B/IP MAC (IP octets + big-endian UDP port) from the
    /// configured socket address. Explicit endpoint registration reconciles the
    /// selected entry with its actual ephemeral port during startup.
    ///
    /// ```
    /// use core::net::Ipv4Addr;
    /// use bacnet_objects::device_identity::NetworkPortEntry;
    ///
    /// let entry = NetworkPortEntry::bip(1, 0, Ipv4Addr::LOCALHOST, 47808);
    /// assert_eq!(entry.instance, 1);
    /// assert_eq!(entry.udp_port, 47808);
    /// ```
    pub fn bip(instance: u32, network_number: u32, ip: Ipv4Addr, udp_port: u16) -> Self {
        let o = ip.octets();
        let mut mac = MacAddr::new();
        mac.extend_from_slice(&o);
        mac.extend_from_slice(&udp_port.to_be_bytes());
        Self {
            instance,
            network_type: NetworkType::IPV4.to_raw(),
            network_number,
            mac,
            ip: o,
            ipv6: [0; 16],
            udp_port,
            sc: None,
        }
    }

    /// B/IPv6 entry (Annex U) with the configured address and UDP port
    /// (possibly unbound).
    ///
    /// The VMAC is a zero placeholder: registering the port on a started
    /// `Bip6Transport` publishes the VMAC the transport uses, with its
    /// actual UDP port.
    ///
    /// ```
    /// use core::net::Ipv6Addr;
    /// use bacnet_objects::device_identity::NetworkPortEntry;
    ///
    /// let entry = NetworkPortEntry::bip6(1, 0, Ipv6Addr::LOCALHOST, 47808);
    /// assert_eq!(entry.ipv6, Ipv6Addr::LOCALHOST.octets());
    /// assert_eq!(entry.mac.as_slice(), &[0, 0, 0]);
    /// ```
    pub fn bip6(instance: u32, network_number: u32, ip: Ipv6Addr, udp_port: u16) -> Self {
        Self::bip6_with_vmac(instance, network_number, ip, udp_port, [0; 3])
    }

    /// [`bip6`](Self::bip6) with a known VMAC.
    pub(super) fn bip6_with_vmac(
        instance: u32,
        network_number: u32,
        ip: Ipv6Addr,
        udp_port: u16,
        vmac: [u8; 3],
    ) -> Self {
        Self {
            instance,
            network_type: NetworkType::IPV6.to_raw(),
            network_number,
            mac: MacAddr::from_slice(&vmac),
            ip: [0; 4],
            ipv6: ip.octets(),
            udp_port,
            sc: None,
        }
    }

    /// The Object_Name the port's object gets: `port-<instance>`.
    pub fn object_name(&self) -> alloc::string::String {
        crate::common::numbered_name("port-", self.instance)
    }

    /// Build the declared configuration; this does not inspect an active port.
    pub(super) fn build_object(&self) -> Result<NetworkPortObject, Error> {
        let network_number = u16::try_from(self.network_number)
            .map_err(|_| Error::invalid_config("network number must be 0..65534"))?;
        let name = self.object_name();
        // Configured B/IP/SC capacity, independently of Device62/role limits.
        // Live transport association and capability validation are separate.
        let apdu_length = 1476;
        if self.sc.is_some() && !self.is_sc_port() {
            return Err(Error::InvalidConfig(
                Refusal::new("Network Port {} has a BACnet/SC profile but is not a BACnet/SC port")
                    .with_value(u64::from(self.instance)),
            ));
        }
        if self.network_type == NetworkType::IPV4.to_raw() {
            // Public entry fields must describe one configured address. Reject
            // divergent input instead of storing one MAC while deriving another
            // in either database builder.
            let [a, b, c, d] = self.ip;
            let [hi, lo] = self.udp_port.to_be_bytes();
            if self.mac.as_slice() != [a, b, c, d, hi, lo] {
                return Err(Error::invalid_config(
                    "B/IP MAC must match configured IPv4 address and UDP port",
                ));
            }
            if self.ipv6 != [0; 16] {
                return Err(Error::invalid_config(
                    "a B/IP entry carries no IPv6 address",
                ));
            }
            NetworkPortObject::new_bip(
                self.instance,
                name,
                BipPortConfig {
                    network_number,
                    apdu_length,
                    ip_address: self.ip,
                    udp_port: self.udp_port,
                    ..Default::default()
                },
            )
        } else if self.network_type == NetworkType::IPV6.to_raw() {
            NetworkPortObject::new_bip6(
                self.instance,
                name,
                Bip6PortConfig {
                    network_number,
                    apdu_length,
                    ip_address: self.ipv6,
                    udp_port: self.udp_port,
                    vmac: self.vmac()?,
                    ..Default::default()
                },
            )
        } else if is_sc_type(self.network_type) {
            let vmac = <[u8; 6]>::try_from(self.mac.as_slice())
                .map_err(|_| Error::invalid_config("BACnet/SC MAC must be a 6-octet VMAC"))?;
            NetworkPortObject::new_sc_with_profile(
                self.instance,
                name,
                network_number,
                vmac,
                apdu_length,
                self.sc.clone().unwrap_or_default(),
            )
        } else {
            NetworkPortObject::new_non_bip(
                self.instance,
                name,
                NetworkType::from_raw(self.network_type),
                network_number,
                self.mac.clone(),
                apdu_length,
            )
        }
    }

    /// SC entry keyed by VMAC (no B/IP socket fields), of type
    /// [`SC_PROPRIETARY_NETWORK_TYPE`]: its port reads that type below claim
    /// 24 and SECURE_CONNECT from 24 (#2852).
    ///
    /// IP octets stay zero and the UDP port stays 0: SC has no B/IP socket.
    /// The VMAC must equal the SC link's: a start on that link
    /// ([`check_sc_link_ports`]) refuses another.
    ///
    /// ```
    /// use bacnet_objects::device_identity::NetworkPortEntry;
    /// use bacnet_objects::network_port::SC_PROPRIETARY_NETWORK_TYPE;
    ///
    /// let entry = NetworkPortEntry::sc(2, 7, [2; 6]);
    /// assert_eq!(entry.network_type, SC_PROPRIETARY_NETWORK_TYPE.to_raw());
    /// assert!(entry.is_sc_port());
    /// ```
    pub fn sc(instance: u32, network_number: u32, vmac: [u8; 6]) -> Self {
        Self {
            instance,
            network_type: SC_PROPRIETARY_NETWORK_TYPE.to_raw(),
            network_number,
            mac: MacAddr::from_slice(&vmac),
            ip: [0; 4],
            ipv6: [0; 16],
            udp_port: 0,
            sc: Some(ScPortProfile::default()),
        }
    }

    /// The same entry with the BACnet/SC profile `profile`: the certificate
    /// File instances its port names (#2852). Building the port refuses a
    /// profile on an entry that is not a BACnet/SC port, and one
    /// [`ScPortProfile::check`] refuses.
    ///
    /// ```
    /// use bacnet_objects::device_identity::NetworkPortEntry;
    /// use bacnet_objects::network_port::{ScCertificateFiles, ScPortProfile};
    ///
    /// let files = ScCertificateFiles { operational: 40, issuers: [41, 42], signing_request: 43 };
    /// let entry = NetworkPortEntry::sc(2, 7, [2; 6])
    ///     .with_sc_profile(ScPortProfile::default().with_certificate_files(files));
    /// assert_eq!(entry.sc.unwrap().certificate_files, files);
    /// ```
    pub fn with_sc_profile(mut self, profile: ScPortProfile) -> Self {
        self.sc = Some(profile);
        self
    }

    /// Whether this declared port belongs to a BACnet/SC link (#2852): its
    /// type is one an SC port is declared with
    /// ([`SC_PROPRIETARY_NETWORK_TYPE`] or SECURE_CONNECT) and its MAC is a
    /// six-octet VMAC. Every entry [`sc`](Self::sc) builds is one. A
    /// VIRTUAL entry never is: VIRTUAL is the type of a virtual network
    /// (Clause H.2), which this stack gives its loopback ports.
    pub fn is_sc_port(&self) -> bool {
        is_sc_type(self.network_type) && self.mac.len() == 6
    }

    /// A B/IPv6 entry's VMAC: exactly three octets (Annex U.1.3), and no
    /// IPv4 address beside its IPv6 one.
    pub(super) fn vmac(&self) -> Result<[u8; 3], Error> {
        if self.ip != [0; 4] {
            return Err(Error::invalid_config(
                "a B/IPv6 entry carries no IPv4 address",
            ));
        }
        <[u8; 3]>::try_from(self.mac.as_slice())
            .map_err(|_| Error::invalid_config("B/IPv6 MAC must be a 3-octet VMAC"))
    }
}

/// Whether `network_type` is one a BACnet/SC port is declared with.
pub(crate) fn is_sc_type(network_type: u32) -> bool {
    network_type == SC_PROPRIETARY_NETWORK_TYPE.to_raw()
        || network_type == NetworkType::SECURE_CONNECT.to_raw()
}

/// The declared ports of `ports` that belong to a BACnet/SC link (#2852):
/// those [`NetworkPortEntry::is_sc_port`] takes. The one rule for which
/// ports those are; [`check_sc_link_ports`] holds them to the link's VMAC,
/// and the SC endpoint builder hands their MACs to the SC link spec, which
/// compares them again (the transport is below this crate).
///
/// ```
/// use bacnet_objects::device_identity::{NetworkPortEntry, sc_link_ports};
/// use core::net::Ipv4Addr;
///
/// let ports = [
///     NetworkPortEntry::bip(1, 10, Ipv4Addr::LOCALHOST, 47808),
///     NetworkPortEntry::sc(2, 20, [2; 6]),
/// ];
/// let sc: Vec<_> = sc_link_ports(&ports)?.map(|port| port.instance).collect();
/// assert_eq!(sc, [2]);
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
///
/// # Errors
///
/// [`Error::InvalidConfig`] naming the first VIRTUAL entry whose MAC has six
/// octets. Beside a BACnet/SC link that is almost certainly the link's port
/// declared as this stack once declared it, which the checks would
/// otherwise pass over without a word; declare it with
/// [`NetworkPortEntry::sc`].
pub fn sc_link_ports(
    ports: &[NetworkPortEntry],
) -> Result<impl Iterator<Item = &NetworkPortEntry>, Error> {
    if let Some(old) = ports
        .iter()
        .find(|port| port.network_type == NetworkType::VIRTUAL.to_raw() && port.mac.len() == 6)
    {
        return Err(Error::InvalidConfig(
            Refusal::new(
                "Network Port {} is VIRTUAL with a 6-octet MAC beside a BACnet/SC link: \
                 declare the BACnet/SC port with NetworkPortEntry::sc",
            )
            .with_value(u64::from(old.instance)),
        ));
    }
    Ok(ports.iter().filter(|port| port.is_sc_port()))
}

/// The start check of a device on or beside a BACnet/SC link (#2852): every
/// port [`sc_link_ports`] picks from `ports` must carry `vmac`, the link's
/// VMAC, however many there are. `None` for a device on a router's
/// application port beside a BACnet/SC router port: the application port
/// does not give the router ports' VMACs, and a router may have several
/// BACnet/SC ports, each with its own, so there is no one VMAC to compare
/// with. Only the refusal [`sc_link_ports`] makes is made then.
///
/// The SC endpoint builder, the SC server builder, an endpoint node's
/// start and a server's own start each run it with the VMAC the link is
/// configured with, before the link starts. A server seated on a running
/// link runs it with `None`, as that link's VMAC may have changed since,
/// so there the six-octet VIRTUAL entry is refused and no VMAC compared.
///
/// ```
/// use bacnet_objects::device_identity::{NetworkPortEntry, check_sc_link_ports};
///
/// let ports = [NetworkPortEntry::sc(2, 20, [2; 6])];
/// assert!(check_sc_link_ports(&ports, Some(&[2; 6])).is_ok());
/// assert!(check_sc_link_ports(&ports, Some(&[9; 6])).is_err());
/// assert!(check_sc_link_ports(&ports, None).is_ok());
/// ```
///
/// # Errors
///
/// [`sc_link_ports`]'s, then [`Error::InvalidConfig`] naming the first
/// BACnet/SC port whose MAC is not `vmac`.
pub fn check_sc_link_ports(ports: &[NetworkPortEntry], vmac: Option<&[u8]>) -> Result<(), Error> {
    let mut sc_ports = sc_link_ports(ports)?;
    let Some(vmac) = vmac else {
        return Ok(());
    };
    match sc_ports.find(|port| port.mac.as_slice() != vmac) {
        Some(other) => Err(Error::InvalidConfig(
            Refusal::new("Network Port {} is a BACnet/SC port whose VMAC is not the link's")
                .with_value(u64::from(other.instance)),
        )),
        None => Ok(()),
    }
}
