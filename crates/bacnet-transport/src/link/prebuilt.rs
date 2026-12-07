//! [`Prebuilt`]: the link spec for a transport the caller built.

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::port::TransportPort;

/// A transport the caller built, as a link: a loopback transport, a test
/// double, an Ethernet transport, a router's application port.
///
/// It checks nothing and reads nothing of the node. Its handles are empty
/// unless [`handles`](Self::handles) gives the ones taken from the
/// transport. It does not check that the transport is unstarted either: a
/// transport that has been started refuses the second
/// [`start`](TransportPort::start) its new owner makes.
///
/// ```
/// use bacnet_transport::link::{LinkNode, Prebuilt};
/// use bacnet_transport::loopback::LoopbackTransport;
///
/// let (transport, _peer) = LoopbackTransport::pair(vec![1], vec![2]);
/// let open = Prebuilt::new(transport).open_now(LinkNode::silent())?;
/// assert!(open.handles.frame_tap.is_none());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[must_use = "a link spec does nothing until it is opened"]
pub struct Prebuilt<T> {
    transport: T,
    handles: LinkHandles,
}

impl<T: TransportPort + 'static> Prebuilt<T> {
    /// `transport`, unstarted, as a link.
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            handles: LinkHandles::default(),
        }
    }

    /// The handles taken from the transport before it was given, for its
    /// owner to keep.
    pub fn handles(mut self, handles: LinkHandles) -> Self {
        self.handles = handles;
        self
    }

    /// Open the link without waiting: the transport as given.
    ///
    /// # Errors
    ///
    /// None; the `Result` is the shape every link's `open_now` has.
    pub fn open_now(self, _node: LinkNode<'_>) -> Result<OpenLink<T>, Error> {
        Ok(OpenLink::new(self.transport, self.handles))
    }
}

impl<T: TransportPort + 'static> super::Sealed for Prebuilt<T> {}

impl<T: TransportPort + 'static> LinkSpec for Prebuilt<T> {
    type Transport = T;
    type Peer = MacAddr;

    fn validate(&self, _node: LinkNode<'_>) -> Result<(), Error> {
        Ok(())
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<T>, Error>> + Send + use<T> {
        std::future::ready(self.open_now(node))
    }

    /// `None`: the transport's own address is read once it has started.
    fn binding_reference(&self) -> Option<MacAddr> {
        None
    }

    /// The transport's own answer.
    fn data_link(&self) -> Option<DataLink> {
        self.transport.data_link()
    }

    fn peer_mac(peer: &MacAddr) -> MacAddr {
        peer.clone()
    }
}
