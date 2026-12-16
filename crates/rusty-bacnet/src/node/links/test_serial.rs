//! The serial port a test gives an MS/TP link in place of the operating
//! system's, for `MstpEndpoint` and `BACnetNode.mstp` alike, and the raw
//! frames a test peer exchanges over its other end.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_encoding::apdu::{Apdu, ConfirmedRequest, encode_apdu};
use bacnet_encoding::npdu::{Npdu, encode_npdu};
use bacnet_transport::mstp::codec::{self, FrameType};
use bacnet_transport::mstp::{Echo, LoopbackSerial, SerialPort};
use bacnet_transport::mstp_serial::{SerialConfig, TokioSerialPort};
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::error::Error;
use bytes::BytesMut;
use pyo3::PyResult;

/// The station of the node under test, and of the test's raw-frame peer.
pub(crate) const SESSION_MAC: u8 = 3;
pub(crate) const PEER_MAC: u8 = 7;

pub(crate) type SerialOpener = Arc<dyn Fn(&SerialConfig) -> PyResult<TestSerial> + Send + Sync>;

pub(crate) enum TestSerial {
    Real(TokioSerialPort),
    Injected(Box<TrackedSerial>),
    /// The test drives the other end as a raw-frame MS/TP peer.
    Peer(LoopbackSerial),
}
pub(crate) struct TrackedSerial {
    pub(crate) serial: LoopbackSerial,
    pub(crate) _peer: LoopbackSerial,
    pub(crate) live: Arc<AtomicUsize>,
    /// The echo declared for it; the injected port itself returns nothing.
    pub(crate) echo: Echo,
}
impl Drop for TrackedSerial {
    fn drop(&mut self) {
        self.live.fetch_sub(1, Ordering::SeqCst);
    }
}
impl TestSerial {
    /// Declare the echo, as `TokioSerialPort::with_echo` does. A peer
    /// loopback then hears its own writes.
    pub(crate) fn with_echo(self, echo: Echo) -> Self {
        match self {
            Self::Real(port) => Self::Real(port.with_echo(echo)),
            Self::Injected(mut port) => {
                port.echo = echo;
                Self::Injected(port)
            }
            Self::Peer(port) => Self::Peer(port.with_echo(echo)),
        }
    }
}
impl SerialPort for TestSerial {
    fn echo(&self) -> Echo {
        match self {
            Self::Real(port) => port.echo(),
            Self::Injected(port) => port.echo,
            Self::Peer(port) => port.echo(),
        }
    }
    async fn write(&self, data: &[u8]) -> Result<(), Error> {
        match self {
            Self::Real(port) => port.write(data).await,
            Self::Injected(port) => port.serial.write(data).await,
            Self::Peer(port) => port.write(data).await,
        }
    }
    async fn drain(&self) -> Result<(), Error> {
        match self {
            Self::Real(port) => port.drain().await,
            Self::Injected(port) => port.serial.drain().await,
            Self::Peer(port) => port.drain().await,
        }
    }
    async fn read(&self, buf: &mut [u8]) -> Result<usize, Error> {
        match self {
            Self::Real(port) => port.read(buf).await,
            Self::Injected(port) => port.serial.read(buf).await,
            Self::Peer(port) => port.read(buf).await,
        }
    }
}

/// The other end of the serial port a start opened last.
pub(crate) type PeerEnd = Arc<Mutex<Option<LoopbackSerial>>>;

/// An opener that leaves the other end of each port it opens in the slot
/// beside it, for the test to drive as a raw-frame peer.
pub(crate) fn peer_opener() -> (SerialOpener, PeerEnd) {
    let peer = PeerEnd::default();
    let opener = Arc::new({
        let peer = Arc::clone(&peer);
        move |_: &SerialConfig| {
            let (serial, other) = LoopbackSerial::pair();
            *peer.lock().unwrap() = Some(other);
            Ok(TestSerial::Peer(serial))
        }
    });
    (opener, peer)
}

/// An opener that counts the ports it opened, and those still open.
pub(crate) fn counting_opener() -> (SerialOpener, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let (opens, live) = (Arc::<AtomicUsize>::default(), Arc::<AtomicUsize>::default());
    let opener: SerialOpener = Arc::new({
        let (opens, live) = (Arc::clone(&opens), Arc::clone(&live));
        move |_| {
            opens.fetch_add(1, Ordering::SeqCst);
            live.fetch_add(1, Ordering::SeqCst);
            let (serial, peer) = LoopbackSerial::pair();
            Ok(TestSerial::Injected(Box::new(TrackedSerial {
                serial,
                _peer: peer,
                live: Arc::clone(&live),
                echo: Echo::None,
            })))
        }
    });
    (opener, opens, live)
}

/// The confirmed request `service` with `parameters`, from a requester that
/// accepts 1476-octet APDUs, in a Data Expecting Reply frame from the peer.
pub(crate) fn request_frame(
    invoke_id: u8,
    service: ConfirmedServiceChoice,
    parameters: BytesMut,
) -> Vec<u8> {
    let mut apdu = BytesMut::new();
    encode_apdu(
        &mut apdu,
        &Apdu::ConfirmedRequest(ConfirmedRequest {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: None,
            max_apdu_length: 1476,
            invoke_id,
            sequence_number: None,
            proposed_window_size: None,
            service_choice: service,
            service_request: parameters.freeze(),
        }),
    )
    .unwrap();
    let mut npdu = BytesMut::new();
    encode_npdu(
        &mut npdu,
        &Npdu {
            expecting_reply: true,
            payload: apdu.freeze(),
            ..Npdu::default()
        },
    )
    .unwrap();
    let mut wire = Vec::new();
    codec::Frame::new(
        FrameType::BACNET_DATA_EXPECTING_REPLY,
        SESSION_MAC,
        PEER_MAC,
        &npdu,
    )
    .encode_to_sink(&mut wire)
    .unwrap();
    wire
}

/// Reads the session's frames until its answer to the peer comes, and
/// returns that frame's type and NPDU. An extended frame's data is
/// COBS-decoded in place.
pub(crate) async fn answer_to_peer(peer: &LoopbackSerial) -> (FrameType, Vec<u8>) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut buf = [0u8; 2048];
    loop {
        let read = tokio::time::timeout_at(deadline, peer.read(&mut buf))
            .await
            .expect("the session answered")
            .unwrap();
        let (frame, _) = codec::decode_frame_in_place(&mut buf[..read]).unwrap();
        let data_frame = matches!(
            frame.header.frame_type,
            FrameType::BACNET_DATA_NOT_EXPECTING_REPLY
                | FrameType::BACNET_EXTENDED_DATA_NOT_EXPECTING_REPLY
        );
        if frame.header.destination == PEER_MAC && data_frame {
            return (frame.header.frame_type, frame.data.to_vec());
        }
    }
}
