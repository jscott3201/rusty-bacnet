//! The BACnet/SC port (#2852): a Network Port at the application protocol
//! level whose Network_Type and rows follow the Protocol_Revision its device
//! claims.
//!
//! Annex AB.1.8, as Addendum 135-2020cc amends it, has an SC port carry a
//! vendor's own network type for claims up to 23 and SECURE_CONNECT from 24.
//! Ours is [`SC_PROPRIETARY_NETWORK_TYPE`]. An SC port no longer reads
//! VIRTUAL, the type of a virtual network (Clause H.2), which this stack
//! gives its loopback ports, so the identity checks can tell the two apart
//! ([`sc_link_ports`](crate::device_identity::sc_link_ports)).
//!
//! Below claim 24 the port serves the common application rows: the SC
//! property identifiers are revision 24 ones. From 24 it serves the rows of
//! Table 12-71.8 (`sc_rows`): the link's settings, copied when the port is
//! published, the hub connector state and the connection records
//! (`sc_records`), read live from the link, and the identifiers of its
//! certificate Files. A port with no link lent (a test, or one a device on
//! another link declares) reports the settings' defaults, NO_HUB_CONNECTION
//! and hubs never connected. A port whose declaration lends a hub
//! ([`ScHubFunction`](super::ScHubFunction)) also serves the hub function
//! rows, read live from that hub.
//!
//! Revision 24 also has the port take writes to its direct-connect
//! settings, its Command and those Files, each of which it takes only
//! through a change token (`sc_change`), on a server that can put them into
//! effect and a link that can change. A server refuses to start with a port
//! at claim 24 that could not (design note §4.3).

use alloc::sync::Arc;

use bacnet_types::MacAddr;
use bacnet_types::enums::NetworkType;
use bacnet_types::error::Error;
use bacnet_types::protocol_revision::ProtocolRevision;
use bacnet_types::sc_port::{ScPortSettings, ScPortStatus, uri_fits_row};

use super::{NetworkPortObject, PortType, ScPortProfile};
use crate::prelude::*;

/// The Network_Type a BACnet/SC port reads while its device claims a
/// revision below 24: 64, the lowest of the values Clause 23.1 leaves to
/// vendors (Table 23-1 reserves 0 to 63). From 24 the port reads
/// SECURE_CONNECT.
pub const SC_PROPRIETARY_NETWORK_TYPE: NetworkType = NetworkType::from_raw(64);

/// The most direct-connect accept URIs the port shows.
pub(super) const MAX_ACCEPT_URIS: usize = 16;

/// The Network_Type of a BACnet/SC port in a device claiming `claimed`.
pub(super) fn sc_network_type(claimed: ProtocolRevision) -> NetworkType {
    if claimed >= ProtocolRevision::R24 {
        NetworkType::SECURE_CONNECT
    } else {
        SC_PROPRIETARY_NETWORK_TYPE
    }
}

/// What a BACnet/SC port holds beyond the common rows.
pub(super) struct ScPort {
    /// What the declaration chose: the certificate File instances, and the
    /// hub function lent, if any.
    pub(super) profile: ScPortProfile,
    /// The link's settings, copied when the port was last published; the
    /// defaults until then.
    pub(super) settings: ScPortSettings,
    /// The link's live view, lent when the port was last published.
    pub(super) status: Option<Arc<dyn ScPortStatus>>,
    /// What the port holds for its writable settings (`sc_change`).
    pub(super) changes: super::sc_change::ScChangeState,
}

impl NetworkPortObject {
    /// A BACnet/SC port: `vmac` is its MAC_Address until its link reports
    /// the one it uses. It reads [`SC_PROPRIETARY_NETWORK_TYPE`] as its
    /// Network_Type and serves the common application rows while its
    /// database claims a revision below 24, and SECURE_CONNECT with the
    /// BACnet/SC rows from 24, where a server starts with it only if it can
    /// put the port's changes into effect (#2852). Its certificate Files are the
    /// [`ScCertificateFiles::DEFAULT`](super::ScCertificateFiles::DEFAULT)
    /// instances; [`new_sc_with_profile`](Self::new_sc_with_profile) names
    /// others. The checks are [`new_non_bip`](Self::new_non_bip)'s.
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
    /// let mut db = ObjectDatabase::with_protocol_revision(ProtocolRevision::R23);
    /// db.add(Box::new(NetworkPortObject::new_sc(2, "port-2", 7, [2; 6], 1476)?))?;
    /// let port = db.get(&oid).unwrap();
    /// let network_type = port.read_property(PropertyIdentifier::NETWORK_TYPE, None)?;
    /// assert_eq!(network_type, PropertyValue::Enumerated(SC_PROPRIETARY_NETWORK_TYPE.to_raw()));
    /// db.set_protocol_revision(ProtocolRevision::R24)?;
    /// let network_type = db.get(&oid).unwrap().read_property(PropertyIdentifier::NETWORK_TYPE, None)?;
    /// assert_eq!(network_type, PropertyValue::Enumerated(NetworkType::SECURE_CONNECT.to_raw()));
    /// # Ok::<(), bacnet_types::error::Error>(())
    /// ```
    pub fn new_sc(
        instance: u32,
        name: impl Into<String>,
        network_number: u16,
        vmac: [u8; 6],
        apdu_length: u32,
    ) -> Result<Self, Error> {
        Self::new_sc_with_profile(
            instance,
            name,
            network_number,
            vmac,
            apdu_length,
            ScPortProfile::default(),
        )
    }

    /// [`new_sc`](Self::new_sc) with the certificate File instances
    /// `profile` names, which [`ScPortProfile::check`] must take.
    pub fn new_sc_with_profile(
        instance: u32,
        name: impl Into<String>,
        network_number: u16,
        vmac: [u8; 6],
        apdu_length: u32,
        profile: ScPortProfile,
    ) -> Result<Self, Error> {
        profile.check()?;
        let mut port = Self::new_application(
            instance,
            name.into(),
            PortType::SecureConnect,
            network_number,
            MacAddr::from_slice(&vmac),
            apdu_length,
        )?;
        port.sc = Some(Box::new(ScPort {
            profile,
            settings: ScPortSettings::default(),
            status: None,
            changes: Default::default(),
        }));
        Ok(port)
    }

    /// The port's BACnet/SC state, when it is an SC port.
    pub(super) fn sc_port(&self) -> Option<&ScPort> {
        self.sc.as_deref()
    }

    /// Whether this is a BACnet/SC port.
    pub(crate) fn is_sc_internal(&self) -> bool {
        self.sc.is_some()
    }

    /// The VMAC the port was built with, whatever its link reports now.
    pub(crate) fn configured_mac_internal(&self) -> &MacAddr {
        &self.mac_address
    }

    /// The certificate File instances, for an SC port.
    pub(crate) fn sc_profile_internal(&self) -> Option<&ScPortProfile> {
        self.sc_port().map(|sc| &sc.profile)
    }

    /// Whether the port's declaration lends a hub: its device runs the hub
    /// function on this port, and the port serves the hub function rows
    /// from claim 24. `false` for a port that is not a BACnet/SC port.
    ///
    /// The hub's TLS configuration is the application's, built through the
    /// hub's own API, so a port with a lent hub refuses every write to its
    /// certificate Files, whoever asks (#2852, decision of 2026-12-07);
    /// this is what that refusal reads.
    pub fn sc_hub_lent(&self) -> bool {
        (self.sc_port()).is_some_and(|sc| sc.profile.hub_function.is_some())
    }

    /// The hub function an SC port's declaration lends, if any.
    pub(crate) fn sc_hub_function_internal(&self) -> Option<&super::ScHubFunction> {
        self.sc_port()?.profile.hub_function.as_ref()
    }

    /// The link's view an SC port was lent, if any.
    pub(crate) fn sc_status_internal(&self) -> Option<Arc<dyn ScPortStatus>> {
        self.sc.as_deref()?.status.clone()
    }

    /// Lend an SC port its link's view, `None` for none, and copy the
    /// settings the link started with (their defaults when it reports
    /// none). A URI that doesn't fit a row is shown empty, and said once
    /// here. Does nothing to another port.
    pub(crate) fn lend_sc_status_internal(&mut self, status: Option<Arc<dyn ScPortStatus>>) {
        let oid = self.oid;
        let Some(sc) = self.sc.as_deref_mut() else {
            return;
        };
        let mut settings = status
            .as_ref()
            .and_then(|status| status.settings())
            .unwrap_or_default();
        let mut blanked = 0usize;
        let mut fit = |uri: &mut String| {
            if !uri_fits_row(uri) {
                uri.clear();
                blanked += 1;
            }
        };
        fit(&mut settings.primary_hub_uri);
        fit(&mut settings.failover_hub_uri);
        if let Some(uris) = settings.direct_accept_uris.as_mut() {
            let dropped = uris.len().saturating_sub(MAX_ACCEPT_URIS);
            uris.truncate(MAX_ACCEPT_URIS);
            uris.iter_mut().for_each(&mut fit);
            blanked += dropped;
        }
        if blanked != 0 {
            log_warn!(
                object = %oid,
                blanked = blanked,
                "a BACnet/SC URI is too long or not printable ASCII, or past the 16 a row \
                 shows; the port shows it empty or leaves it out"
            );
        }
        sc.settings = settings;
        sc.status = status;
        // A link that starts again runs with its own settings: what was
        // written and not activated is gone (Clause 12.56.13 leaves that
        // to the device).
        sc.changes.published();
    }
}
