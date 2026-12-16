//! Link specs: one type per data link that holds the link's settings,
//! checks them without I/O and opens the transport (#2928).
//!
//! A [`LinkSpec`] is what a builder is generic over, so the settings of a
//! link are written once and not once per builder. A spec holds only what
//! describes the link: no request timers and no Device settings. What a
//! link must agree on with the node it serves (a BACnet/SC device UUID, the
//! instance a B/IPv6 VMAC comes from) reaches it as a [`LinkNode`].
//!
//! | Spec | Transport | Feature |
//! |---|---|---|
//! | [`BipLink`] | [`BipTransport`](crate::bip::BipTransport) | none |
//! | `Bip6Link` | `Bip6Transport` | `ipv6` |
//! | `ScHubLink` | `ScTransport<TlsWebSocket>` | `sc-tls` |
//! | [`ScSocketLink`] | [`ScTransport<W>`](crate::sc::ScTransport) | none |
//! | [`MstpLink`] | [`MstpTransport<S>`](crate::mstp::MstpTransport) | none |
//! | [`Prebuilt`] | any transport the caller built | none |
//! | [`Mapped`] | another spec's transport inside the caller's own type | none |
//!
//! ```
//! use std::net::Ipv4Addr;
//!
//! use bacnet_transport::link::{BipLink, LinkNode, LinkSpec};
//!
//! let link = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
//! link.validate(LinkNode::silent())?;
//! let open = link.open_now(LinkNode::silent())?;
//! assert!(open.handles.bip.is_some());
//! # Ok::<(), bacnet_types::error::Error>(())
//! ```

use std::future::Future;

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use crate::bip::{BvlcClientStatus, BvlcTableReader};
use crate::mstp::MstpDiagnostics;
use crate::port::TransportPort;
use crate::sc::ScLinkMonitor;
use crate::tap::FrameTap;

mod bip;
#[cfg(feature = "ipv6")]
mod bip6;
mod mapped;
mod mstp;
mod prebuilt;
mod sc;

pub use bip::BipLink;
#[cfg(feature = "ipv6")]
#[cfg_attr(docsrs, doc(cfg(feature = "ipv6")))]
pub use bip6::Bip6Link;
pub use mapped::Mapped;
pub use mstp::MstpLink;
pub use prebuilt::Prebuilt;
#[cfg(feature = "sc-tls")]
#[cfg_attr(docsrs, doc(cfg(feature = "sc-tls")))]
pub use sc::ScHubLink;
pub use sc::ScSocketLink;

#[cfg(test)]
mod tests;

/// One link's settings: checked without I/O, then opened into a transport.
///
/// Every spec but the BACnet/SC hub link also has an inherent `open_now`,
/// which opens without waiting; its [`open`](Self::open) returns that
/// result at once.
///
/// The trait is sealed: only this module's specs implement it, so a spec
/// can gain a method without breaking anyone. A transport an application
/// built itself goes through [`Prebuilt`].
pub trait LinkSpec: sealed::Sealed + Send + Sized {
    /// The transport this link opens.
    type Transport: TransportPort + 'static;
    /// How a setting names one station on this link.
    type Peer;

    /// Every check that needs no I/O, the link's agreement with `node`
    /// included. [`open`](Self::open) makes the same checks first.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidConfig`] for the first setting refused.
    fn validate(&self, node: LinkNode<'_>) -> Result<(), Error>;

    /// The unstarted transport and the handles taken from it. Only a
    /// BACnet/SC hub link touches the network here: it dials.
    ///
    /// `node` is read before this returns and the future borrows nothing
    /// of it, so a builder may fill a [`LinkNode`] from a local port list
    /// and hand the future to another task.
    ///
    /// # Errors
    ///
    /// What [`validate`](Self::validate) refuses, and for a link that
    /// dials, the dial's error.
    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<Self::Transport>, Error>> + Send + use<Self>;

    /// What a source Audit binding on this link is checked against before
    /// the link is open: the address a binding must not name. `None` when
    /// the link has nothing to check until it has started.
    fn binding_reference(&self) -> Option<Self::Peer>;

    /// The kind of link this spec opens, when it is known before the link
    /// is open: what the opened transport's
    /// [`data_link`](TransportPort::data_link) will say. A builder reads it
    /// for the rules that depend on the kind of link, before anything is
    /// dialed: a B/IP link's bindings are socket addresses, and an identity
    /// beside a BACnet/SC link is held to the link's VMAC.
    fn data_link(&self) -> Option<DataLink>;

    /// `peer` as a MAC on this link.
    fn peer_mac(peer: &Self::Peer) -> MacAddr;

    /// The BACnet/SC port this link is of, when every connection it makes
    /// goes through one port configuration (#2852): an owner that keeps
    /// the port's stored set puts it in force here before
    /// [`open`](Self::open), so no connection is made under anything
    /// else, and checks a claim of protocol revision 24 against what the
    /// link will run. `None` (the default) for every other link. Present with or
    /// without the `sc-tls` feature, so an owner built without it still
    /// restores.
    fn sc_port(&self) -> Option<&dyn bacnet_types::sc_port::ScPortBeforeDial> {
        None
    }
}

/// What a link may know of the node it will serve, as plain facts: the
/// Device identity type lives above this crate.
///
/// The builder that holds both the link and the identity fills it.
/// [`silent`](Self::silent) is a node with no Device: nothing to agree on.
#[derive(Clone, Copy, Debug, Default)]
#[must_use]
pub struct LinkNode<'a> {
    device_instance: Option<u32>,
    device_uuid: Option<[u8; 16]>,
    sc_port_macs: &'a [MacAddr],
}

impl<'a> LinkNode<'a> {
    /// A node with no Device, or a standalone client given no instance.
    pub const fn silent() -> Self {
        Self {
            device_instance: None,
            device_uuid: None,
            sc_port_macs: &[],
        }
    }

    /// A node whose Device has `instance`.
    pub const fn device(instance: u32) -> Self {
        Self {
            device_instance: Some(instance),
            device_uuid: None,
            sc_port_macs: &[],
        }
    }

    /// The same node, whose identity states `uuid`. An all-zero UUID is one
    /// the identity does not state.
    pub const fn with_device_uuid(mut self, uuid: [u8; 16]) -> Self {
        self.device_uuid = Some(uuid);
        self
    }

    /// The same node, whose identity declares BACnet/SC ports with these
    /// MACs (#2852). Which declared ports those are is the identity's rule,
    /// above this crate: `bacnet_objects::device_identity::sc_link_ports`
    /// picks them, and the builder passes their MACs. A BACnet/SC link
    /// refuses the node unless every one of them is its own VMAC.
    pub const fn with_sc_port_macs(mut self, macs: &'a [MacAddr]) -> Self {
        self.sc_port_macs = macs;
        self
    }

    /// The Device instance, or `None` for a node without one.
    pub const fn device_instance(&self) -> Option<u32> {
        self.device_instance
    }

    /// The device UUID the identity states, or `None` when it states none
    /// (an all-zero UUID included).
    pub fn device_uuid(&self) -> Option<[u8; 16]> {
        self.device_uuid.filter(|uuid| *uuid != [0; 16])
    }

    /// The MAC of each BACnet/SC port the identity declares.
    pub const fn sc_port_macs(&self) -> &'a [MacAddr] {
        self.sc_port_macs
    }
}

/// The seal on [`LinkSpec`]: a supertrait no other crate can name.
mod sealed {
    pub trait Sealed {}
}
pub(crate) use sealed::Sealed;

/// An opened link: the unstarted transport and what was taken from it.
///
/// Only a link spec makes one. `Debug` shows the handles, not the
/// transport.
#[non_exhaustive]
pub struct OpenLink<T> {
    /// The transport, not yet started.
    pub transport: T,
    /// The transport's handles, which stay usable once the transport has
    /// been moved into its owner or wrapped in another type.
    pub handles: LinkHandles,
}

impl<T> OpenLink<T> {
    pub(crate) fn new(transport: T, handles: LinkHandles) -> Self {
        Self { transport, handles }
    }
}

impl<T> std::fmt::Debug for OpenLink<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenLink")
            .field("handles", &self.handles)
            .finish_non_exhaustive()
    }
}

/// What a link gives beside [`TransportPort`]. A field is `None` on a link
/// that has no such thing.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct LinkHandles {
    /// A B/IP link's BVLC status and table reader.
    pub bip: Option<BipHandles>,
    /// The link's frame tap, on the links that have one.
    pub frame_tap: Option<FrameTap>,
    /// An MS/TP link's counters and node state.
    pub mstp: Option<MstpDiagnostics>,
    /// A BACnet/SC link's hub-connector events and status.
    pub sc: Option<ScLinkMonitor>,
}

impl LinkHandles {
    /// The same handles, with a B/IP link's.
    #[must_use]
    pub fn with_bip(mut self, bip: BipHandles) -> Self {
        self.bip = Some(bip);
        self
    }

    /// The same handles, with the link's frame tap.
    #[must_use]
    pub fn with_frame_tap(mut self, tap: FrameTap) -> Self {
        self.frame_tap = Some(tap);
        self
    }

    /// The same handles, with an MS/TP link's diagnostics.
    #[must_use]
    pub fn with_mstp(mut self, diagnostics: MstpDiagnostics) -> Self {
        self.mstp = Some(diagnostics);
        self
    }

    /// The same handles, with a BACnet/SC link's monitor.
    #[must_use]
    pub fn with_sc(mut self, monitor: ScLinkMonitor) -> Self {
        self.sc = Some(monitor);
        self
    }
}

/// A B/IP link's handles.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct BipHandles {
    /// The foreign-device registration and BVLC request status.
    pub status: BvlcClientStatus,
    /// The reader of a BBMD's tables.
    pub tables: BvlcTableReader,
}

impl BipHandles {
    /// The two handles of one B/IP transport: its
    /// [`bvlc_client_status`](crate::bip::BipTransport::bvlc_client_status)
    /// and [`bvlc_table_reader`](crate::bip::BipTransport::bvlc_table_reader).
    pub fn new(status: BvlcClientStatus, tables: BvlcTableReader) -> Self {
        Self { status, tables }
    }
}
