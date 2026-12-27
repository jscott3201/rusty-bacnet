//! Requests sent as often as their caller says, on a test link and paused
//! time (#3188). The client allows three retries throughout.

use std::num::NonZeroU8;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use bacnet_encoding::apdu::{Apdu, ComplexAck, ConfirmedRequest, decode_apdu, encode_apdu};
use bacnet_encoding::npdu::{Npdu, decode_npdu, encode_npdu};
use bacnet_transport::port::ReceivedNpdu;
use bacnet_transport::test_transport::{StartMode, TestTransport, TestTransportHandle};
use bacnet_types::MacAddr;
use bacnet_types::enums::{AbortReason, ConfirmedServiceChoice};
use bacnet_types::error::{Error, RemoteError};
use bytes::{Bytes, BytesMut};
use tokio::task::JoinHandle;
use tokio::time::{Duration, Instant, sleep};

use crate::client::{BACnetClient, ClientConfig, RequestSettings};
use crate::host::with_attempts;

const DEVICE: &[u8] = &[0x02];
const READ: ConfirmedServiceChoice = ConfirmedServiceChoice::READ_PROPERTY;
const TIMEOUT: Duration = Duration::from_secs(1);
const SEGMENT_TIMEOUT: Duration = Duration::from_secs(2);

struct Rig {
    client: Arc<BACnetClient<TestTransport>>,
    link: TestTransportHandle,
    /// How often the last request sent again was.
    resent: Arc<AtomicU8>,
}

impl Rig {
    /// A client that waits [`TIMEOUT`] for an answer, retries three times,
    /// and sends frames of `max_apdu` octets at most.
    async fn new(max_apdu: u16) -> Self {
        let transport = TestTransport::builder()
            .local_mac(&[0x01])
            .start(StartMode::Fresh(64))
            .build();
        let link = transport.handle();
        let config = ClientConfig {
            requests: RequestSettings::new()
                .with_apdu_timeout(TIMEOUT)
                .with_apdu_retries(3)
                .with_segment_timeout(SEGMENT_TIMEOUT),
            max_apdu_length: max_apdu,
            proposed_window_size: 1,
            ..ClientConfig::default()
        };
        let client = BACnetClient::start(config, transport).await.unwrap();
        Self {
            client: Arc::new(client),
            link,
            resent: Arc::default(),
        }
    }

    /// A read of `octets`, sent `most` times at most.
    fn read(&self, octets: usize, most: u8) -> JoinHandle<Result<Bytes, Error>> {
        self.read_in(octets, NonZeroU8::new(most))
    }

    /// The same, sent as the client's settings say when `most` is `None`.
    fn read_in(&self, octets: usize, most: Option<NonZeroU8>) -> JoinHandle<Result<Bytes, Error>> {
        let client = Arc::clone(&self.client);
        let resent = Arc::clone(&self.resent);
        tokio::spawn(async move {
            let data = vec![0x41; octets];
            with_attempts(most, &resent, client.confirmed_request(DEVICE, READ, &data)).await
        })
    }

    /// The `index`th frame sent, as a confirmed request.
    async fn sent(&self, index: usize) -> ConfirmedRequest {
        self.link.sent().wait_for_len(index + 1).await;
        let npdu = decode_npdu(self.link.sent().frame(index).npdu).unwrap();
        match decode_apdu(npdu.payload).unwrap() {
            Apdu::ConfirmedRequest(request) => request,
            other => panic!("frame {index}: {other:?}"),
        }
    }

    /// The device answers `invoke_id` with segment `number` of an answer.
    fn segment(&self, invoke_id: u8, number: u8, more_follows: bool) {
        let ack = Apdu::ComplexAck(ComplexAck {
            segmented: true,
            more_follows,
            invoke_id,
            sequence_number: Some(number),
            proposed_window_size: Some(1),
            service_choice: READ,
            service_ack: Bytes::from(vec![number; 4]),
        });
        let mut payload = BytesMut::new();
        encode_apdu(&mut payload, &ack).unwrap();
        let mut frame = BytesMut::new();
        let npdu = Npdu {
            payload: payload.freeze(),
            ..Npdu::default()
        };
        encode_npdu(&mut frame, &npdu).unwrap();
        let received = ReceivedNpdu::unverified(
            frame.freeze(),
            MacAddr::from_slice(DEVICE),
            false,
            vec![],
            None,
        );
        self.link.inbound().unwrap().try_send(received).unwrap();
    }

    /// No transaction is left open, in the client or its coordinator.
    fn settled(&self) {
        let tsm = self.client.tsm.lock();
        assert_eq!(
            (tsm.pending_count(), tsm.coordinated_active_count()),
            (0, 0)
        );
    }
}

fn timed_out(result: &Result<Bytes, Error>) -> bool {
    matches!(result, Err(Error::Remote(RemoteError::Abort { reason }))
        if *reason == AbortReason::TSM_TIMEOUT)
}

/// Unanswered, it goes out as often as its caller says, never more often
/// than the client's settings allow, and ends as a timeout then. The scope
/// says how often it was sent again.
#[tokio::test(start_paused = true)]
async fn an_unanswered_request_is_sent_as_often_as_its_scope_says() {
    let rig = Rig::new(1476).await;
    let mut before = 0;
    for (most, sent) in [
        (Some(1), 1),
        (Some(2), 2),
        (Some(3), 3),
        (Some(9), 4),
        (None, 4),
    ] {
        let from = Instant::now();
        let read = rig.read_in(4, most.and_then(NonZeroU8::new));
        assert!(timed_out(&read.await.unwrap()));
        assert_eq!(from.elapsed(), sent * TIMEOUT, "{most:?}");
        rig.settled();
        // Nothing of it is left to go later.
        sleep(10 * TIMEOUT).await;
        let sent = usize::try_from(sent).unwrap();
        before += sent;
        assert_eq!(rig.link.sent().len(), before, "{most:?}");
        assert_eq!(usize::from(rig.resent.load(Ordering::Relaxed)), sent - 1);
    }
}

/// The scope says how often a request that is answered was sent first, and
/// takes the answer to its first frame once the second is out.
#[tokio::test(start_paused = true)]
async fn a_scope_tells_how_often_an_answered_request_was_sent() {
    let rig = Rig::new(1476).await;
    let mut before = 0;
    for resent in [2, 0, 1] {
        let read = rig.read(4, 3);
        let invoke_id = rig.sent(before).await.invoke_id;
        sleep(TIMEOUT * u32::from(resent) + TIMEOUT / 2).await;
        rig.segment(invoke_id, 0, true);
        sleep(TIMEOUT / 10).await;
        rig.segment(invoke_id, 1, false);
        assert_eq!(read.await.unwrap().unwrap().len(), 8);
        assert_eq!(rig.resent.load(Ordering::Relaxed), resent);
        before = rig.link.sent().len();
    }
}

/// Two requests at once on one client: the scope is the one's alone.
#[tokio::test(start_paused = true)]
async fn the_scope_is_its_own_request_s() {
    let rig = Rig::new(1476).await;
    let from = Instant::now();
    let once = rig.read(4, 1);
    let client = Arc::clone(&rig.client);
    let usual = tokio::spawn(async move { client.confirmed_request(DEVICE, READ, &[0x41]).await });
    assert!(timed_out(&once.await.unwrap()));
    assert_eq!(from.elapsed(), TIMEOUT);
    assert!(timed_out(&usual.await.unwrap()));
    assert_eq!(from.elapsed(), 4 * TIMEOUT);
    assert_eq!(rig.link.sent().len(), 1 + 4);
    assert_eq!(rig.resent.load(Ordering::Relaxed), 0, "not its own");
}

/// An answer that comes in segments, the last long after the request timer
/// would have run out, is taken whole.
#[tokio::test(start_paused = true)]
async fn an_answer_in_segments_is_not_cut_off() {
    let rig = Rig::new(1476).await;
    let from = Instant::now();
    let read = rig.read(4, 1);
    let invoke_id = rig.sent(0).await.invoke_id;
    for number in 0..4u8 {
        sleep(TIMEOUT * 4 / 5).await;
        rig.segment(invoke_id, number, number < 3);
    }
    let answer = read.await.unwrap().unwrap();
    assert_eq!(answer.len(), 16);
    assert!(from.elapsed() > 3 * TIMEOUT);
}

/// A request that goes out in segments ends when its first window, sent as
/// often as its scope says, gets no acknowledgement. That is no request sent
/// again.
#[tokio::test(start_paused = true)]
async fn an_unacknowledged_window_is_sent_as_often() {
    for most in [1, 2] {
        let rig = Rig::new(50).await;
        let from = Instant::now();
        let read = rig.read(100, most);
        assert!(rig.sent(0).await.segmented);
        assert!(timed_out(&read.await.unwrap()));
        assert_eq!(from.elapsed(), SEGMENT_TIMEOUT * u32::from(most));
        rig.settled();
        sleep(10 * SEGMENT_TIMEOUT).await;
        assert_eq!(rig.link.sent().len(), usize::from(most));
        assert_eq!(rig.resent.load(Ordering::Relaxed), 0);
    }
}
