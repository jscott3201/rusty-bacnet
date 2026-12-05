//! Each peer's share of the server's live segmented senders (#2913): a peer
//! that leaves its segments unacknowledged is refused past its share, before
//! it takes one of the server's permits, while other peers are answered; and
//! every way a sender ends gives its place back.

use super::*;
use crate::server::request_peer::canonical_requester;

/// Longer than any test runs: a sender that gets no SegmentACK stays live.
const NEVER: Duration = Duration::from_secs(3600);

/// Where an answer goes: the link MAC, and the routed source behind it.
type Source<'a> = (&'a MacAddr, Option<&'a NpduAddress>);

struct Bench {
    network: Arc<NetworkLayer<TestTransport>>,
    sent: SendLog,
    registry: Arc<segmented_send::SegmentedSendRegistry>,
    permits: Arc<Semaphore>,
}

impl Bench {
    fn new(registry: segmented_send::SegmentedSendRegistry, permits: usize) -> Self {
        let (network, sent) = recording_network();
        Self {
            network,
            sent,
            registry: Arc::new(registry),
            permits: Arc::new(Semaphore::new(permits)),
        }
    }

    /// Start a three-segment answer to `source` under `invoke_id`, waiting
    /// `segment_timeout` for each SegmentACK, with no retries; returns once
    /// its first frame is out.
    async fn answer(
        &self,
        source: Source<'_>,
        invoke_id: u8,
        segment_timeout: Duration,
    ) -> JoinHandle<()> {
        let before = sent_count(&self.sent);
        let handle = spawn_segmented_complex_ack_from_network_with_options(
            Arc::clone(&self.network),
            Arc::clone(&self.registry),
            Arc::clone(&self.permits),
            SegmentedSendTestRequest {
                source_mac: source.0.clone(),
                source_network: source.1.cloned(),
                invoke_id,
                service_ack_data: vec![0xD7; 128],
                options: SegmentedSendOptions {
                    segment_timeout,
                    max_retries: 0,
                },
            },
        );
        wait_for_sent_len(&self.sent, before + 1).await;
        handle
    }

    /// Start an answer that the server takes on: its first frame is the
    /// first segment.
    async fn accepted(
        &self,
        source: Source<'_>,
        invoke_id: u8,
        timeout: Duration,
    ) -> JoinHandle<()> {
        let handle = self.answer(source, invoke_id, timeout).await;
        let last = sent_count(&self.sent) - 1;
        assert_eq!(complex_ack_sequence(&self.sent, last), 0, "{source:?}");
        handle
    }

    /// Start an answer that the server refuses: an Abort (BUFFER_OVERFLOW)
    /// is all it sends, and its sender ends.
    async fn refused(&self, source: Source<'_>, invoke_id: u8) {
        let handle = self.answer(source, invoke_id, NEVER).await;
        ended(handle).await;
        let last = sent_count(&self.sent) - 1;
        assert_eq!(abort_reason(&self.sent, last), AbortReason::BUFFER_OVERFLOW);
        let Apdu::Abort(abort) = decoded_sent_apdu(&self.sent, last) else {
            unreachable!()
        };
        assert_eq!(abort.invoke_id, invoke_id);
    }

    /// Pass the requester's SegmentACK (or NAK) for `sequence` to the sender.
    async fn ack(&self, source: Source<'_>, invoke_id: u8, negative: bool, sequence: u8) {
        dispatch_test_apdu_from_network(
            &self.network,
            &self.registry,
            source.0,
            source.1.cloned(),
            Apdu::SegmentAck(segment_ack(invoke_id, negative, sequence)),
        )
        .await;
    }

    /// Acknowledge each of the answer's three segments as it comes, its
    /// first already out.
    async fn acknowledge_all(&self, source: Source<'_>, invoke_id: u8) {
        for sequence in 0..3 {
            let before = sent_count(&self.sent);
            self.ack(source, invoke_id, false, sequence).await;
            if sequence < 2 {
                wait_for_sent_len(&self.sent, before + 1).await;
                assert_eq!(complex_ack_sequence(&self.sent, before), sequence + 1);
            }
        }
    }

    fn live(&self, source: Source<'_>) -> usize {
        self.registry
            .peer_live(&canonical_requester(source.0, source.1))
    }
}

async fn ended(handle: JoinHandle<()>) {
    tokio::time::timeout(Duration::from_secs(1), handle)
        .await
        .expect("the sender should end")
        .expect("the sender should not panic");
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_never_acknowledges_is_refused_at_its_share_and_others_are_answered() {
    let share = RequestAdmissionPolicy::default().max_segmented_responses_per_peer;
    assert_eq!(share, 8, "the default share");
    // One permit more than the share stands for the server's other 120:
    // without the share, this peer alone would take them all.
    let bench = Bench::new(segmented_send::SegmentedSendRegistry::default(), share + 1);
    assert_eq!(bench.registry.peer_limit(), share);
    let greedy = test_mac(30);
    let mut held = Vec::new();
    for invoke_id in 0..share as u8 {
        held.push(bench.accepted((&greedy, None), invoke_id, NEVER).await);
    }
    assert_eq!(bench.live((&greedy, None)), share);

    // Past its share, refused before it takes one of the server's permits.
    for invoke_id in share as u8..2 * share as u8 {
        bench.refused((&greedy, None), invoke_id).await;
    }
    assert_eq!(bench.permits.available_permits(), 1);
    assert_eq!(bench.registry.lock().len(), share);
    assert_eq!(
        bench.registry.refusals(),
        (0, share as u64),
        "counted as the peer's"
    );

    // Another peer's answer is sent whole, and its place given back.
    let polite = test_mac(31);
    let answer = bench.accepted((&polite, None), 0x40, NEVER).await;
    assert_eq!(bench.live((&polite, None)), 1);
    bench.acknowledge_all((&polite, None), 0x40).await;
    ended(answer).await;
    let frames = sent_count(&bench.sent);
    assert!(
        (frames - 3..frames).all(|index| sent_link_destination(&bench.sent, index) == polite),
        "the second peer's three segments"
    );
    assert_eq!(bench.live((&polite, None)), 0);
    assert_eq!(bench.live((&greedy, None)), share);
    for handle in held {
        handle.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn each_way_a_sender_ends_gives_its_place_back() {
    let bench = Bench::new(
        segmented_send::SegmentedSendRegistry::new(1),
        MAX_SEG_SENDERS,
    );
    let mac = test_mac(32);
    let peer = (&mac, None);

    // Its last segment acknowledged.
    let answer = bench.accepted(peer, 1, NEVER).await;
    bench.refused(peer, 2).await;
    bench.acknowledge_all(peer, 1).await;
    ended(answer).await;
    assert_eq!(bench.live(peer), 0);

    // The requester's Abort.
    let answer = bench.accepted(peer, 3, NEVER).await;
    bench.refused(peer, 4).await;
    dispatch_test_apdu(
        &bench.network,
        &bench.registry,
        &mac,
        Apdu::Abort(AbortPdu {
            sent_by_server: false,
            invoke_id: 3,
            abort_reason: AbortReason::OTHER,
        }),
    )
    .await;
    ended(answer).await;
    assert_eq!(bench.live(peer), 0);

    // The server's own Abort: a NAK asks for segment 1 again, with no
    // retries left.
    let answer = bench.accepted(peer, 5, NEVER).await;
    let before = sent_count(&bench.sent);
    bench.ack(peer, 5, false, 0).await;
    wait_for_sent_len(&bench.sent, before + 1).await;
    assert_eq!(complex_ack_sequence(&bench.sent, before), 1);
    bench.ack(peer, 5, true, 0).await;
    ended(answer).await;
    let last = sent_count(&bench.sent) - 1;
    assert_eq!(abort_reason(&bench.sent, last), AbortReason::TSM_TIMEOUT);
    assert_eq!(bench.live(peer), 0);

    // No SegmentACK before the segment timeout, with no retries.
    let answer = bench.accepted(peer, 6, Duration::from_millis(50)).await;
    bench.refused(peer, 7).await;
    ended(answer).await;
    assert_eq!(bench.live(peer), 0);

    // Cancelled, as stop() and a dropped task do.
    let answer = bench.accepted(peer, 8, NEVER).await;
    answer.abort();
    assert!(answer.await.unwrap_err().is_cancelled());
    assert_eq!(bench.live(peer), 0);
    let answer = bench.accepted(peer, 9, NEVER).await;
    answer.abort();
    let _ = answer.await;
    assert_eq!(bench.registry.refusals(), (0, 3));
    assert_eq!(bench.registry.peers_live(), 0);
    assert_eq!(bench.permits.available_permits(), MAX_SEG_SENDERS);
}

#[tokio::test(start_paused = true)]
async fn a_replaced_sender_gives_its_place_back() {
    let bench = Bench::new(
        segmented_send::SegmentedSendRegistry::new(2),
        MAX_SEG_SENDERS,
    );
    let mac = test_mac(33);
    let peer = (&mac, None);
    let old = bench.accepted(peer, 1, NEVER).await;
    let new = bench.accepted(peer, 1, NEVER).await;
    ended(old).await;
    assert_eq!(bench.live(peer), 1, "only the newer sender");
    let other = bench.accepted(peer, 2, NEVER).await;
    assert_eq!(bench.live(peer), 2);
    bench.refused(peer, 3).await;
    new.abort();
    other.abort();
    let _ = (new.await, other.await);
    assert_eq!(bench.live(peer), 0);
}

#[tokio::test(start_paused = true)]
async fn a_replacement_from_a_peer_at_its_share_is_refused() {
    // A share of one, held by the answer under Invoke ID 1: a newer answer
    // under the same requester and Invoke ID needs a place of its own first.
    let bench = Bench::new(
        segmented_send::SegmentedSendRegistry::new(1),
        MAX_SEG_SENDERS,
    );
    let mac = test_mac(38);
    let peer = (&mac, None);
    let old = bench.accepted(peer, 1, NEVER).await;
    bench.refused(peer, 1).await;
    assert_eq!(bench.registry.refusals(), (0, 1), "counted as the peer's");
    assert_eq!(bench.live(peer), 1);
    assert_eq!(bench.registry.lock().len(), 1);
    assert_eq!(bench.permits.available_permits(), MAX_SEG_SENDERS - 1);

    // The older answer was not replaced: it goes on to its last segment.
    assert!(!old.is_finished());
    bench.acknowledge_all(peer, 1).await;
    ended(old).await;
    assert_eq!(bench.live(peer), 0);
    assert_eq!(bench.permits.available_permits(), MAX_SEG_SENDERS);
}

#[tokio::test(start_paused = true)]
async fn a_routed_source_is_the_peer_request_admission_counts() {
    let bench = Bench::new(
        segmented_send::SegmentedSendRegistry::new(1),
        MAX_SEG_SENDERS,
    );
    let router = test_mac(34);
    let other_router = test_mac(35);
    // Behind the router, the same MAC as the router's on two networks.
    let on_5 = NpduAddress {
        network: 5,
        mac_address: router.clone(),
    };
    let on_6 = NpduAddress {
        network: 6,
        ..on_5.clone()
    };
    let local = (&router, None);
    let routed_5 = (&router, Some(&on_5));
    let routed_6 = (&router, Some(&on_6));
    let routed_5_elsewhere = (&other_router, Some(&on_5));

    // Request admission's own key: the routed source when there is one,
    // whichever router it came through; otherwise the link MAC.
    let key = |(mac, network): Source<'_>| canonical_requester(mac, network);
    assert_ne!(key(local), key(routed_5));
    assert_ne!(key(routed_5), key(routed_6));
    assert_eq!(key(routed_5), key(routed_5_elsewhere));

    let mut held = Vec::new();
    for (invoke_id, source) in [local, routed_5, routed_6].into_iter().enumerate() {
        held.push(bench.accepted(source, invoke_id as u8, NEVER).await);
        let last = sent_count(&bench.sent) - 1;
        assert_eq!(sent_npdu_destination(&bench.sent, last), source.1.cloned());
    }
    bench.refused(routed_5_elsewhere, 3).await;
    for source in [local, routed_5, routed_6] {
        assert_eq!(bench.live(source), 1, "{source:?}");
    }
    assert_eq!(bench.registry.peers_live(), 3);
    for handle in held {
        handle.abort();
    }
}

#[tokio::test(start_paused = true)]
async fn a_refusal_at_the_server_cap_is_counted_apart_and_holds_no_peer_place() {
    let bench = Bench::new(segmented_send::SegmentedSendRegistry::default(), 0);
    let mac = test_mac(36);
    bench.refused((&mac, None), 1).await;
    assert_eq!(bench.registry.refusals(), (1, 0));
    assert_eq!(bench.registry.peers_live(), 0);
}

#[tokio::test(start_paused = true)]
async fn the_peer_share_is_checked_before_the_server_permit() {
    // One permit and a share of one: the peer's second answer finds both
    // taken, and is refused at its share, the check made first.
    let bench = Bench::new(segmented_send::SegmentedSendRegistry::new(1), 1);
    let mac = test_mac(37);
    let held = bench.accepted((&mac, None), 1, NEVER).await;
    bench.refused((&mac, None), 2).await;
    assert_eq!(bench.registry.refusals(), (0, 1));
    assert_eq!(bench.permits.available_permits(), 0);
    held.abort();
    let _ = held.await;
    assert_eq!(bench.permits.available_permits(), 1);
}

#[test]
fn the_share_is_positive_and_within_the_semaphore_bound() {
    for bad in [0, Semaphore::MAX_PERMITS + 1] {
        let policy = RequestAdmissionPolicy {
            max_segmented_responses_per_peer: bad,
            ..RequestAdmissionPolicy::default()
        };
        let error = policy.validate().unwrap_err().to_string();
        assert!(
            error.contains("max_segmented_responses_per_peer"),
            "{error}"
        );
    }
    for good in [1, MAX_SEG_SENDERS, Semaphore::MAX_PERMITS] {
        let policy = RequestAdmissionPolicy {
            max_segmented_responses_per_peer: good,
            ..RequestAdmissionPolicy::default()
        };
        assert!(policy.validate().is_ok(), "{good}");
    }
}
