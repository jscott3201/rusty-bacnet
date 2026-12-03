//! The owner on a link: what it takes, asks and answers (#2839). A node
//! here is a layer over the shared test transport with the owner run the
//! way a host runs it; the tests speak as the other stations on the link.
use super::*;
use crate::network_number::{CUE_HOLD_MAX, CUE_HOLD_MIN};
use bacnet_transport::port::{ReceivedNpdu, TransportProvenance};
use bacnet_transport::test_transport::{SendLog, TestTransport};
use bacnet_types::MacAddr;
use bytes::Bytes;
use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio::time::sleep;

const WHAT_IS: &[u8] = &[1, 0x80, 0x12];
const ROUTER: u8 = 9;
const STRANGER: u8 = 66;
/// The node's APDU timeout, so its window is twelve seconds.
const APDU_TIMEOUT: Duration = Duration::from_secs(3);
const PAST_THE_WINDOW: Duration = Duration::from_millis(12_100);
const PAST_THE_CHECK: Duration = Duration::from_millis(3_100);
const TICK: Duration = Duration::from_millis(1);

fn number_is(number: u16, flag: u8) -> Vec<u8> {
    let [high, low] = number.to_be_bytes();
    vec![1, 0x80, 0x13, high, low, flag]
}

fn router_query(network: u16) -> Vec<u8> {
    let [high, low] = network.to_be_bytes();
    vec![1, 0x80, 0x00, high, low]
}

/// A store whose number was set by configuration.
struct Configured(NetworkNumber, LocalNetworkNumber);

impl NumberStore for Configured {
    async fn apply(&mut self, announcement: Option<(u16, u8)>) -> Option<NetworkNumber> {
        if let Some((number, flag)) = announcement {
            self.0.observe(number, flag);
        }
        self.1.publish(self.0);
        Some(self.0)
    }
}

struct Node {
    network: Arc<NetworkLayer<TestTransport>>,
    sent: SendLog,
    inbound: mpsc::Sender<ReceivedNpdu>,
    task: JoinHandle<()>,
}

impl Drop for Node {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Node {
    /// A node that holds no number.
    async fn start() -> Self {
        Self::with(Held::new).await
    }

    async fn with<S: NumberStore + 'static>(store: impl FnOnce(LocalNetworkNumber) -> S) -> Self {
        let (inbound, rx) = mpsc::channel(64);
        let builder = TestTransport::builder()
            .local_mac(&[1])
            .number_controls()
            .inbound(rx);
        let sent = builder.sent();
        let mut network = NetworkLayer::new(builder.build());
        let (mut controls, drops) = network
            .enable_network_control_receiver_counting_drops()
            .unwrap();
        let mut apdus = network.start().await.unwrap();
        let network = Arc::new(network);
        let slot = network.local_network_number().clone();
        let reports = RouterReports::new(Some(drops));
        let mut owner = NumberOwner::new(
            store(slot.clone()),
            slot,
            NumberWaits::for_node(APDU_TIMEOUT),
            reports.clone(),
        );
        let link = Arc::clone(&network);
        let task = tokio::spawn(async move {
            // The layer hands controls on only while its APDUs are taken.
            let pump = async { while apdus.recv().await.is_some() {} };
            let (queue, mut queued) = mpsc::channel(64);
            let hand_off = async {
                while let Some(control) = controls.recv().await {
                    reports.offer(&control);
                    if let Some(received) = Received::heard(&control) {
                        queue.try_send(received).unwrap();
                    }
                }
            };
            let numbers = async {
                while let Some(turn) = owner.next(&mut queued).await {
                    if let Some(npdu) = owner.take(turn, &link).await {
                        link.transport().send_broadcast(&npdu).await.unwrap();
                    }
                }
            };
            tokio::join!(pump, hand_off, numbers);
        });
        Self {
            network,
            sent,
            inbound,
            task,
        }
    }

    fn slot(&self) -> &LocalNetworkNumber {
        self.network.local_network_number()
    }

    /// Station `from` sends `npdu`, by broadcast when `group`.
    async fn hears(&self, from: u8, npdu: &[u8], group: bool) {
        self.inbound
            .send(ReceivedNpdu {
                direct_response: None,
                npdu: Bytes::copy_from_slice(npdu),
                source_mac: MacAddr::from_slice(&[from]),
                link_layer_group: group,
                data_attributes: Vec::new(),
                provenance: TransportProvenance::unverified(),
                reply_tx: None,
            })
            .await
            .unwrap();
        sleep(TICK).await;
    }

    /// What the node broadcast since the last look.
    fn said(&self) -> Vec<Vec<u8>> {
        self.sent
            .take()
            .iter()
            .map(|frame| {
                assert!(frame.broadcast, "{frame:?}");
                frame.npdu.to_vec()
            })
            .collect()
    }
}

const NOTHING: [Vec<u8>; 0] = [];

/// The honest path: a router's announcement has the node ask; its answer
/// in the window, with no router routing there, is taken a window and a
/// check later; and the node then answers a question of its own accord.
#[tokio::test(start_paused = true)]
async fn an_answer_to_the_nodes_question_is_taken_after_the_check() {
    let node = Node::start().await;
    node.hears(ROUTER, &number_is(7, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    assert_eq!(node.slot().get(), None);
    node.hears(ROUTER, &number_is(7, 1), true).await;
    sleep(PAST_THE_WINDOW).await;
    assert_eq!(node.said(), [router_query(7)]);
    assert_eq!(node.slot().get(), None, "not before the check ends");
    sleep(PAST_THE_CHECK).await;
    assert_eq!(node.slot().get(), Some(7));
    assert_eq!(node.slot().disagreements(), 0);
    // Asked alone, it answers at once, as learned.
    node.hears(STRANGER, WHAT_IS, false).await;
    assert_eq!(node.said(), [number_is(7, 0)]);
}

/// Announcements nobody asked for set nothing, and the questions they call
/// for are paced: one, then none until the hold is over, and the hold
/// doubles.
#[tokio::test(start_paused = true)]
async fn unasked_announcements_set_nothing_and_their_questions_are_paced() {
    let node = Node::start().await;
    node.hears(STRANGER, &number_is(7, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(node.said(), NOTHING, "an unanswered window asks no router");
    node.hears(STRANGER, &number_is(7, 1), true).await;
    assert_eq!(node.said(), NOTHING, "inside the hold");
    sleep(CUE_HOLD_MIN).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()], "the hold is over");
    sleep(PAST_THE_WINDOW + CUE_HOLD_MIN).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    assert_eq!(node.said(), NOTHING, "the second hold is twice the first");
    sleep(CUE_HOLD_MIN).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    assert_eq!(node.slot().get(), None);
    assert_eq!(node.slot().disagreements(), 0);
    // A long quiet starts the holds over.
    sleep(CUE_HOLD_MAX * 3).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    sleep(PAST_THE_WINDOW + CUE_HOLD_MIN).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()], "the first hold again");
}

/// Two numbers in one window decide nothing, whatever their flags, and no
/// router is asked.
#[tokio::test(start_paused = true)]
async fn answers_that_disagree_decide_nothing() {
    let node = Node::start().await;
    node.hears(ROUTER, &number_is(7, 0), true).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    node.hears(ROUTER, &number_is(7, 0), true).await;
    node.hears(STRANGER, &number_is(8, 1), true).await;
    sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(node.said(), NOTHING);
    assert_eq!(node.slot().get(), None);
    assert_eq!(node.slot().disagreements(), 1);
}

/// A router on the link answering that it routes to the agreed number
/// refuses it: a link is never a network one of its routers routes to.
#[tokio::test(start_paused = true)]
async fn a_router_routing_to_the_number_refuses_it() {
    let node = Node::start().await;
    node.hears(STRANGER, &number_is(7, 1), true).await;
    node.hears(STRANGER, &number_is(7, 1), true).await;
    sleep(PAST_THE_WINDOW).await;
    assert_eq!(node.said(), [WHAT_IS.to_vec(), router_query(7)]);
    // I-Am-Router-To-Network listing 7 among others.
    node.hears(ROUTER, &[1, 0x80, 0x01, 0, 3, 0, 7], true).await;
    sleep(PAST_THE_CHECK).await;
    assert_eq!(node.slot().get(), None);
    assert_eq!(node.slot().disagreements(), 1);
}

/// A question another part of the node asked, a seated client's at its
/// first need, opens the window as the owner's own does.
#[tokio::test(start_paused = true)]
async fn a_question_asked_through_the_slot_opens_the_window() {
    let node = Node::start().await;
    let ask =
        node.network
            .send_network_message(NetworkMessageType::WHAT_IS_NETWORK_NUMBER, &[], None);
    node.slot().asking(ask).await.unwrap();
    assert!(node.slot().asked());
    assert_eq!(node.said(), [WHAT_IS.to_vec()]);
    node.hears(ROUTER, &number_is(7, 0), true).await;
    assert_eq!(node.said(), NOTHING, "an answer, so no question of its own");
    sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
    assert_eq!(node.said(), [router_query(7)]);
    assert_eq!(node.slot().get(), Some(7));
}

/// A configured number is the node's whatever it hears: nothing is asked,
/// no window opens, and the node answers with it as configured.
#[tokio::test(start_paused = true)]
async fn a_configured_number_asks_nothing_and_stays() {
    let node = Node::with(|slot| Configured(NetworkNumber::configured(5).unwrap(), slot)).await;
    for flag in [0, 1] {
        node.hears(STRANGER, &number_is(7, flag), true).await;
        node.hears(STRANGER, &number_is(7, flag), true).await;
        sleep(PAST_THE_WINDOW + PAST_THE_CHECK).await;
        assert_eq!(node.said(), NOTHING, "flag {flag}");
        assert_eq!(node.slot().get(), Some(5));
    }
    assert!(!node.slot().asked());
    assert_eq!(node.slot().disagreements(), 0);
    node.hears(STRANGER, WHAT_IS, false).await;
    assert_eq!(node.said(), [number_is(5, 1)]);
}

/// The waits a host takes for its node, and the test hook that replaces
/// them on one thread.
#[test]
fn a_nodes_waits_follow_its_apdu_timeout() {
    let waits = NumberWaits::for_node(Duration::from_secs(30));
    assert_eq!(
        waits,
        NumberWaits {
            window: Duration::from_secs(32),
            check: Duration::from_secs(30),
            hold_min: CUE_HOLD_MIN,
            hold_max: CUE_HOLD_MAX,
        }
    );
    let quick = NumberWaits {
        window: TICK,
        check: TICK,
        hold_min: TICK,
        hold_max: TICK,
    };
    waits_for_tests(Some(quick));
    assert_eq!(NumberWaits::for_node(Duration::from_secs(30)), quick);
    waits_for_tests(None);
    assert_eq!(NumberWaits::for_node(Duration::from_secs(30)), waits);
}
