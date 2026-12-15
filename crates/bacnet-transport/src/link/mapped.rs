//! [`Mapped`]: another link spec whose transport goes inside the caller's
//! own transport type.

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{LinkNode, LinkSpec, OpenLink};
use crate::port::TransportPort;

/// The link `L`, with its transport passed through `F` once it is open:
/// for an owner that keeps several kinds of link in one type, such as an
/// enum over [`AnyTransport`](crate::any::AnyTransport).
///
/// Everything else is `L`'s: its checks, its peers and its handles, which
/// are taken before the transport is wrapped and so stay usable. `F` must
/// pass every [`TransportPort`] call through to the transport it is given.
/// A builder's `map_transport` makes one.
///
/// ```
/// use std::net::Ipv4Addr;
///
/// use bacnet_transport::any::AnyTransport;
/// use bacnet_transport::link::{BipLink, LinkNode, LinkSpec, Mapped};
///
/// # #[tokio::main(flavor = "current_thread")]
/// # async fn main() -> Result<(), bacnet_types::error::Error> {
/// let link = BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::LOCALHOST);
/// let any = Mapped::new(link, AnyTransport::from);
/// let open = any.open(LinkNode::silent()).await?;
/// assert!(matches!(open.transport, AnyTransport::Bip(_)));
/// assert!(open.handles.bip.is_some());
/// # Ok(())
/// # }
/// ```
#[must_use = "a link spec does nothing until it is opened"]
pub struct Mapped<L, F> {
    link: L,
    wrap: F,
}

impl<L, F> Mapped<L, F> {
    /// `link`, whose transport `wrap` wraps once it is open.
    pub fn new(link: L, wrap: F) -> Self {
        Self { link, wrap }
    }
}

impl<L, F> super::Sealed for Mapped<L, F> {}

impl<L, U, F> LinkSpec for Mapped<L, F>
where
    L: LinkSpec,
    U: TransportPort + 'static,
    F: FnOnce(L::Transport) -> U + Send,
{
    type Transport = U;
    type Peer = L::Peer;

    fn validate(&self, node: LinkNode<'_>) -> Result<(), Error> {
        self.link.validate(node)
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<U>, Error>> + Send + use<L, U, F> {
        // `L` reads the node before its future is returned, so this one
        // borrows nothing of it either.
        let opening = self.link.open(node);
        let wrap = self.wrap;
        async move {
            let OpenLink { transport, handles } = opening.await?;
            Ok(OpenLink::new(wrap(transport), handles))
        }
    }

    fn binding_reference(&self) -> Option<L::Peer> {
        self.link.binding_reference()
    }

    fn data_link(&self) -> Option<DataLink> {
        self.link.data_link()
    }

    fn peer_mac(peer: &L::Peer) -> MacAddr {
        L::peer_mac(peer)
    }

    #[cfg(feature = "sc-tls")]
    fn sc_port_tls(&self) -> Option<&crate::sc_tls::ScPortTls> {
        self.link.sc_port_tls()
    }
}
