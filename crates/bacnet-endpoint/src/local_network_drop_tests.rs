//! The Number controls a node's network-number owner has no room for are
//! counted in the node's counters (#2640), as the client seat's control
//! drops are, not dropped silently.
use super::*;
use bacnet_test_support::spin_until;
use tokio::sync::Semaphore;

/// As many controls as the owner's queue holds: the endpoint core's
/// `NUMBER_CONTROL_QUEUE`.
const OWNER_QUEUE: u64 = 256;
/// A station on the link that is no router.
const FORGER: u8 = 66;

/// A Network-Number-Is for `number` from a station that is no router.
fn number_is(number: u16) -> Bytes {
    let [high, low] = number.to_be_bytes();
    Bytes::copy_from_slice(&[1, 0x80, 0x13, high, low, 0])
}

/// The owner is held at its first control: the announcement it hears
/// first cues its question, which the link holds. The owner's queue then
/// takes as many controls as it holds, and each one after is counted.
#[tokio::test(start_paused = true)]
async fn number_controls_past_the_owners_full_queue_are_counted() {
    let (inbound, input) = mpsc::channel(1_024);
    let (outbound, sent) = mpsc::channel(32);
    let held = Arc::new(Semaphore::new(0));
    let gate = Arc::clone(&held);
    let transport = TestTransport::builder()
        .local_mac(&mac(SELF))
        .inbound(input)
        .number_controls()
        .normal_bip(host(SELF))
        .on_bip_broadcast_endpoint(|| Some(host(255)))
        .on_send(move |frame| {
            let question = frame.npdu.as_ref() == WHAT_IS;
            let _ = outbound.try_send(Sent {
                link: frame.mac,
                npdu: frame.npdu,
                attributes: frame.attributes,
            });
            let gate = Arc::clone(&gate);
            async move {
                if question {
                    let _held = gate.acquire().await;
                }
                Ok(())
            }
        })
        .build();
    let mut endpoint = Endpoint::on(transport, inbound, sent, |node| Kind::Device.node(node)).await;
    endpoint.start(false).await;
    let dropped = |endpoint: &Endpoint| {
        endpoint
            .node
            .counters()
            .classifier
            .number_control_full_drops
    };
    assert_eq!(dropped(&endpoint), 0);

    let past = 3;
    for _ in 0..1 + OWNER_QUEUE + past {
        endpoint
            .deliver(mac(FORGER), number_is(REMOTE_NETWORK), true)
            .await;
    }
    spin_until(
        "the controls past the owner's queue to be counted",
        async || dropped(&endpoint) == past,
    )
    .await;
    assert_eq!(
        endpoint.node.policy_counters().number_control_full_drops,
        past
    );
    held.add_permits(1);
    endpoint.stop().await;
}
