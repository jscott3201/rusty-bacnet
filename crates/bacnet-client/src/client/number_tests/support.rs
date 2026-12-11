use super::super::{BACnetClient, ClientConfig};
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::TestTransport;
use bacnet_types::MacAddr;
use bytes::Bytes;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;
use tokio::sync::{Semaphore, mpsc};

/// How long a step may take in these tests: their bound before the shared
/// helpers (#2917). On the paused clock a bound lets time jump to the next
/// timer, and a longer one would let the harness's 5 s APDU timeout (the
/// router check after an answer window) and the windows themselves fire
/// inside it and send or settle in the awaited step's place.
const BEFORE_THE_APDU_TIMEOUT: Duration = Duration::from_secs(3);

/// [`bacnet_test_support::bounded_for`] at [`BEFORE_THE_APDU_TIMEOUT`].
#[track_caller]
pub fn bounded<F: IntoFuture>(future: F) -> impl Future<Output = F::Output> {
    bacnet_test_support::bounded_for(BEFORE_THE_APDU_TIMEOUT, future)
}

pub const QUERY: &[u8] = &[1, 0x80, 0x12];
pub struct Sent {
    pub npdu: Bytes,
    pub destination: MacAddr,
}
pub struct Gates {
    pub entered: Semaphore,
    pub release: Semaphore,
    pub dropped: Semaphore,
    pub stop_entered: Semaphore,
    pub stop_release: Semaphore,
    pub hold_stop: AtomicBool,
    pub transport_dropped: Semaphore,
}
struct Signal<'a>(&'a Semaphore);
impl Drop for Signal<'_> {
    fn drop(&mut self) {
        self.0.add_permits(1);
    }
}
/// A link that takes the local Number controls, records every send (either
/// kind) in `outbound`, and holds the stop and, with `hold_number`, each
/// broadcast, on `gates`.
pub fn capture(
    inbound: mpsc::Receiver<ReceivedNpdu>,
    outbound: mpsc::Sender<Sent>,
    gates: Arc<Gates>,
    hold_number: bool,
) -> TestTransport {
    let (stop_gates, drop_gates) = (gates.clone(), gates.clone());
    TestTransport::builder()
        .local_mac(&[1])
        .inbound(inbound)
        .number_controls()
        .on_stop(move || {
            let gates = stop_gates.clone();
            async move {
                gates.stop_entered.add_permits(1);
                if gates.hold_stop.load(Ordering::SeqCst) {
                    gates.stop_release.acquire().await.unwrap().forget();
                }
                Ok(())
            }
        })
        .on_send(move |frame| {
            let (outbound, gates) = (outbound.clone(), gates.clone());
            async move {
                if frame.broadcast && hold_number {
                    let _drop = Signal(&gates.dropped);
                    gates.entered.add_permits(1);
                    gates.release.acquire().await.unwrap().forget();
                }
                outbound
                    .send(Sent {
                        npdu: frame.npdu,
                        destination: frame.mac,
                    })
                    .await
                    .unwrap();
                Ok(())
            }
        })
        .on_drop(move || drop_gates.transport_dropped.add_permits(1))
        .build()
}
pub async fn harness(
    hold: bool,
) -> (
    BACnetClient<TestTransport>,
    mpsc::Sender<ReceivedNpdu>,
    mpsc::Receiver<Sent>,
    Arc<Gates>,
) {
    let (inbound, rx) = mpsc::channel(64);
    let (outbound, tx) = mpsc::channel(64);
    let gates = Arc::new(Gates {
        entered: Semaphore::new(0),
        release: Semaphore::new(0),
        dropped: Semaphore::new(0),
        stop_entered: Semaphore::new(0),
        stop_release: Semaphore::new(0),
        hold_stop: AtomicBool::new(false),
        transport_dropped: Semaphore::new(0),
    });
    let client = BACnetClient::start(
        ClientConfig {
            requests: crate::client::RequestSettings::new()
                .with_apdu_timeout(Duration::from_secs(5)),
            ..Default::default()
        },
        capture(rx, outbound, gates.clone(), hold),
    )
    .await
    .unwrap();
    (client, inbound, tx, gates)
}
pub async fn inject(inbound: &mpsc::Sender<ReceivedNpdu>, npdu: &[u8], group: bool) {
    deliver(inbound, npdu, &[2], group).await;
}
/// Hand the client `npdu` as a local broadcast from link MAC `source`.
pub async fn broadcast_from(inbound: &mpsc::Sender<ReceivedNpdu>, npdu: &[u8], source: &[u8]) {
    deliver(inbound, npdu, source, true).await;
}
/// Hand the client `npdu` by unicast from link MAC `source`.
pub async fn inject_from(inbound: &mpsc::Sender<ReceivedNpdu>, npdu: &[u8], source: &[u8]) {
    deliver(inbound, npdu, source, false).await;
}
async fn deliver(inbound: &mpsc::Sender<ReceivedNpdu>, npdu: &[u8], source: &[u8], group: bool) {
    inbound
        .send(ReceivedNpdu {
            npdu: Bytes::copy_from_slice(npdu),
            source_mac: MacAddr::from_slice(source),
            link_layer_group: group,
            data_attributes: vec![],
            provenance: TransportProvenance::unverified(),
            direct_response: None,
            reply_tx: None,
        })
        .await
        .unwrap();
}

/// Take the What-Is-Network-Number the client asks on its first need
/// (#2572), checked to be the next frame it sent and a local broadcast.
pub async fn asked(outbound: &mut mpsc::Receiver<Sent>) {
    let sent = bounded(outbound.recv()).await.unwrap();
    assert!(sent.destination.is_empty(), "a broadcast");
    assert_eq!(
        sent.npdu.as_ref(),
        QUERY,
        "the local What-Is-Network-Number"
    );
}

pub fn number(value: u16, flag: u8) -> Vec<u8> {
    vec![1, 0x80, 0x13, (value >> 8) as u8, value as u8, flag]
}
pub async fn reply(outbound: &mut mpsc::Receiver<Sent>, value: u16) {
    let sent = bounded(outbound.recv()).await.unwrap();
    assert!(sent.destination.is_empty());
    assert_eq!(sent.npdu.as_ref(), number(value, 0));
}

/// The link MAC the tests' router answers from.
pub const ROUTER_MAC: [u8; 1] = [9];

/// Past the window the harness client gives the answers to its question:
/// the longest a node may hold its answer, 10 s, which outlasts its APDU
/// timeout, the 2 s margin, and a little more (#2826).
pub const PAST_THE_WINDOW: Duration = Duration::from_millis(12_100);

/// Teach the harness client `value`, flagged `flag`, the way a router
/// does (#2826): the client asks, the router's answer comes in the window
/// the question opens, and the client takes it once the router check after
/// the window (its APDU timeout, 5 s) finds no router routing there. Runs
/// on paused time; the question, and the check's router query when the
/// number changes, are taken from `outbound`.
pub async fn teach(
    client: &BACnetClient<TestTransport>,
    inbound: &mpsc::Sender<ReceivedNpdu>,
    outbound: &mut mpsc::Receiver<Sent>,
    value: u16,
    flag: u8,
) {
    client.what_is_network_number(None).await.unwrap();
    asked(outbound).await;
    broadcast_from(inbound, &number(value, flag), &ROUTER_MAC).await;
    tokio::time::sleep(PAST_THE_WINDOW + Duration::from_millis(5_100)).await;
    while let Ok(sent) = outbound.try_recv() {
        assert!(sent.destination.is_empty(), "a broadcast");
        let check = [1, 0x80, 0x00, (value >> 8) as u8, value as u8];
        assert_eq!(sent.npdu.as_ref(), check, "the router check alone");
    }
}
