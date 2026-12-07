//! The BACnet/SC port (#2852): a Network Port at the application protocol
//! level whose Network_Type follows the Protocol_Revision its device claims.
//!
//! Annex AB.1.8, as Addendum 135-2020cc amends it, has an SC port carry a
//! vendor's own network type for claims up to 23 and SECURE_CONNECT from 24.
//! Ours is [`SC_PROPRIETARY_NETWORK_TYPE`]. An SC port no longer reads
//! VIRTUAL, the type of a virtual network (Clause H.2), which this stack
//! gives its loopback ports, so the identity checks can tell the two apart
//! ([`sc_link_ports`](crate::device_identity::sc_link_ports)). The port
//! serves the common application rows; its BACnet/SC rows come later
//! (#2852).

use bacnet_types::MacAddr;
use bacnet_types::enums::NetworkType;
use bacnet_types::error::Error;
use bacnet_types::protocol_revision::ProtocolRevision;

use super::{NetworkPortObject, PortType};
use crate::prelude::*;

/// The Network_Type a BACnet/SC port reads while its device claims a
/// revision below 24: 64, the lowest of the values Clause 23.1 leaves to
/// vendors (Table 23-1 reserves 0 to 63). From 24 the port reads
/// SECURE_CONNECT.
pub const SC_PROPRIETARY_NETWORK_TYPE: NetworkType = NetworkType::from_raw(64);

/// The Network_Type of a BACnet/SC port in a device claiming `claimed`.
pub(super) fn sc_network_type(claimed: ProtocolRevision) -> NetworkType {
    if claimed >= ProtocolRevision::R24 {
        NetworkType::SECURE_CONNECT
    } else {
        SC_PROPRIETARY_NETWORK_TYPE
    }
}

impl NetworkPortObject {
    /// A BACnet/SC port: the common application rows, with `vmac` as its
    /// MAC_Address. It reads [`SC_PROPRIETARY_NETWORK_TYPE`] as its
    /// Network_Type until its database claims revision 24 or later, and
    /// SECURE_CONNECT from then on (see the module docs). The checks are
    /// [`new_non_bip`](Self::new_non_bip)'s.
    ///
    /// ```
    /// use bacnet_objects::database::ObjectDatabase;
    /// use bacnet_objects::network_port::{NetworkPortObject, SC_PROPRIETARY_NETWORK_TYPE};
    /// use bacnet_objects::traits::BACnetObject;
    /// use bacnet_types::enums::{NetworkType, ObjectType, PropertyIdentifier};
    /// use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};
    /// use bacnet_types::protocol_revision::ProtocolRevision;
    ///
    /// let oid = ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2)?;
    /// let read = |db: &ObjectDatabase| {
    ///     db.get(&oid).unwrap().read_property(PropertyIdentifier::NETWORK_TYPE, None)
    /// };
    /// let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    /// db.add(Box::new(NetworkPortObject::new_sc(2, "port-2", 7, [2; 6], 1476)?))?;
    /// let proprietary = SC_PROPRIETARY_NETWORK_TYPE.to_raw();
    /// assert_eq!(read(&db)?, PropertyValue::Enumerated(proprietary));
    /// db.set_protocol_revision(ProtocolRevision::R24)?;
    /// assert_eq!(read(&db)?, PropertyValue::Enumerated(NetworkType::SECURE_CONNECT.to_raw()));
    /// # Ok::<(), bacnet_types::error::Error>(())
    /// ```
    pub fn new_sc(
        instance: u32,
        name: impl Into<String>,
        network_number: u16,
        vmac: [u8; 6],
        apdu_length: u32,
    ) -> Result<Self, Error> {
        Self::new_application(
            instance,
            name.into(),
            PortType::SecureConnect,
            network_number,
            MacAddr::from_slice(&vmac),
            apdu_length,
        )
    }
}
