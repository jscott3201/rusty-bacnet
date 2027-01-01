//! [`MstpLink`]: the MS/TP link spec.

use std::time::Duration;

use bacnet_types::MacAddr;
use bacnet_types::data_link::DataLink;
use bacnet_types::error::Error;

use super::{LinkHandles, LinkNode, LinkSpec, OpenLink};
use crate::mstp::{MstpConfig, MstpExecutionMode, MstpTransport, SerialPort};

/// An MS/TP link: one master station on the serial port it is given.
///
/// The defaults are a device's, not a router's: Max_Master 127,
/// Max_Info_Frames 1, 9600 baud, standard frames only, and
/// [`MstpConfig::default`]'s host timeouts and transmit-latency pad, run on
/// Tokio. An MS/TP link agrees on nothing with the node's identity, so
/// [`LinkNode`] is not read.
///
/// ```
/// use bacnet_transport::link::{LinkNode, LinkSpec, MstpLink};
/// use bacnet_transport::mstp::LoopbackSerial;
///
/// let (serial, _peer) = LoopbackSerial::pair();
/// let link = MstpLink::new(serial, 3).extended_frames(true);
/// link.validate(LinkNode::silent())?;
/// let open = link.open_now(LinkNode::silent())?;
/// assert!(open.handles.mstp.is_some());
/// # Ok::<(), bacnet_types::error::Error>(())
/// ```
#[must_use = "a link spec does nothing until it is opened"]
pub struct MstpLink<S: SerialPort> {
    serial: S,
    config: MstpConfig,
    execution_mode: MstpExecutionMode,
}

impl<S: SerialPort> MstpLink<S> {
    /// An MS/TP link over `serial` with the whole link configuration
    /// `config`, for a caller that already holds one: every field is the
    /// caller's, none this spec's default. Runs on Tokio unless
    /// [`execution_mode`](Self::execution_mode) says otherwise.
    pub fn from_config(serial: S, config: MstpConfig) -> Self {
        Self {
            serial,
            config,
            execution_mode: MstpExecutionMode::default(),
        }
    }

    /// An MS/TP link over `serial` for the station `station`.
    pub fn new(serial: S, station: u8) -> Self {
        let link = MstpConfig::default();
        Self {
            serial,
            config: MstpConfig {
                this_station: station,
                max_master: 127,
                max_info_frames: 1,
                baud_rate: 9600,
                // A device, not a router: standard frames unless asked for
                // (Clause 9.3 requires extended frames of routers only).
                extended_frames: false,
                usage_timeout: link.usage_timeout,
                reply_timeout: link.reply_timeout,
                transmit_latency_pad: link.transmit_latency_pad,
            },
            execution_mode: MstpExecutionMode::default(),
        }
    }

    /// Max_Master, the highest master address on the link (at most 127).
    pub fn max_master(mut self, max_master: u8) -> Self {
        self.config.max_master = max_master;
        self
    }

    /// Max_Info_Frames, the information frames per token use (at least 1).
    pub fn max_info_frames(mut self, frames: u8) -> Self {
        self.config.max_info_frames = frames;
        self
    }

    /// The baud rate the bit-time timers come from. See
    /// [`MstpConfig::baud_rate`].
    pub fn baud_rate(mut self, baud_rate: u32) -> Self {
        self.config.baud_rate = baud_rate;
        self
    }

    /// Take and send extended frames; off by default. See
    /// [`MstpConfig::extended_frames`].
    pub fn extended_frames(mut self, enabled: bool) -> Self {
        self.config.extended_frames = enabled;
        self
    }

    /// T_usage_timeout. See [`MstpConfig::usage_timeout`].
    pub fn usage_timeout(mut self, timeout: Duration) -> Self {
        self.config.usage_timeout = timeout;
        self
    }

    /// T_reply_timeout. See [`MstpConfig::reply_timeout`].
    pub fn reply_timeout(mut self, timeout: Duration) -> Self {
        self.config.reply_timeout = timeout;
        self
    }

    /// The pad that covers a host's transmit latency. See
    /// [`MstpConfig::transmit_latency_pad`].
    pub fn transmit_latency_pad(mut self, pad: Duration) -> Self {
        self.config.transmit_latency_pad = pad;
        self
    }

    /// Where the MS/TP node runs. See [`MstpExecutionMode`].
    pub fn execution_mode(mut self, mode: MstpExecutionMode) -> Self {
        self.execution_mode = mode;
        self
    }

    /// The link configuration the transport is built with.
    pub fn config(&self) -> &MstpConfig {
        &self.config
    }

    /// The transport's own checks: [`MstpConfig::validate`], then the
    /// serial port's echo setting.
    fn check(&self) -> Result<(), Error> {
        self.config.validate()?;
        self.serial.echo().validate()
    }

    /// Open the link without waiting: the unstarted transport over the
    /// serial port, with its diagnostics and frame tap. The port is not
    /// used until the transport starts.
    ///
    /// # Errors
    ///
    /// What [`validate`](LinkSpec::validate) refuses.
    pub fn open_now(self, _node: LinkNode<'_>) -> Result<OpenLink<MstpTransport<S>>, Error> {
        self.check()?;
        let transport =
            MstpTransport::new(self.serial, self.config).with_execution_mode(self.execution_mode);
        let handles = LinkHandles {
            mstp: Some(transport.diagnostics()),
            frame_tap: Some(transport.frame_tap().clone()),
            ..LinkHandles::default()
        };
        Ok(OpenLink::new(transport, handles))
    }
}

impl<S: SerialPort> super::Sealed for MstpLink<S> {}

impl<S: SerialPort> LinkSpec for MstpLink<S> {
    type Transport = MstpTransport<S>;
    type Peer = u8;

    fn validate(&self, _node: LinkNode<'_>) -> Result<(), Error> {
        self.check()
    }

    fn open(
        self,
        node: LinkNode<'_>,
    ) -> impl Future<Output = Result<OpenLink<MstpTransport<S>>, Error>> + Send + use<S> {
        std::future::ready(self.open_now(node))
    }

    /// This station: a binding may not name it.
    fn binding_reference(&self) -> Option<u8> {
        Some(self.config.this_station)
    }

    fn data_link(&self) -> Option<DataLink> {
        Some(DataLink::Mstp)
    }

    fn peer_mac(peer: &u8) -> MacAddr {
        MacAddr::from_slice(&[*peer])
    }
}
