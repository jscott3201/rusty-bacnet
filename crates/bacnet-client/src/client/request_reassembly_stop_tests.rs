//! Stops beside each other wait for the reassembly task (#2637): its join
//! is shared as the client's other tasks' are, so no stop returns while it
//! still runs, and none that is cancelled leaves it unjoined.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as sync_mpsc;

use super::*;

/// Long enough that no transfer's timer runs during the test.
const LONG_TSEG_MS: u64 = 60_000;

/// A lab whose link, once `hold` is set, holds the next send inside the
/// sender's poll: it tells `held`, then waits for `release`. A task held
/// there is in the middle of a poll, which an abort cannot end.
async fn lab_holding_a_send(
    hold: &Arc<AtomicBool>,
    held: sync_mpsc::Sender<()>,
    release: sync_mpsc::Receiver<()>,
) -> Lab {
    let (input, rx) = mpsc::channel(512);
    let hold = Arc::clone(hold);
    let release = std::sync::Mutex::new(release);
    let transport = TestTransport::builder()
        .local_mac(&CLIENT)
        .inbound(rx)
        .on_send(move |_| {
            if hold.swap(false, Ordering::AcqRel) {
                held.send(()).unwrap();
                let _ = release.lock().unwrap().recv();
            }
            async { Ok(()) }
        })
        .build();
    let log = transport.sent();
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .segmentation(Segmentation::SEGMENTED_BOTH)
        .apdu_segment_timeout_ms(LONG_TSEG_MS)
        .build()
        .await
        .unwrap();
    Lab {
        client,
        input,
        log,
        seen: 0,
    }
}

/// Two stops at once both wait for the reassembly task to end, however
/// long that takes. Here the task is held inside one poll, sending a
/// SegmentAck the link holds: an aborted task ends only once that poll
/// returns, so neither stop may return until the test lets the send go.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stops_at_once_both_wait_for_the_reassembly_task_to_end() {
    let hold = Arc::new(AtomicBool::new(false));
    let (held_tx, held) = sync_mpsc::channel();
    let (release, release_rx) = sync_mpsc::channel();
    let mut lab = lab_holding_a_send(&hold, held_tx, release_rx).await;
    let parts = segments(19, COV, &cov_body(54), 8, 1);
    lab.from(&PEER, &parts[0]).await;
    segment_ack(lab.next(&PEER).await, 19, 0, false, 1);
    let table = lab.table().unwrap();
    hold.store(true, Ordering::Release);
    lab.from(&PEER, &parts[1]).await;
    held.recv_timeout(WAIT)
        .expect("the task is sending the second SegmentAck");

    let first = lab.client.stop();
    let second = lab.client.stop();
    tokio::pin!(first, second);
    let early = timeout(Duration::from_millis(300), async {
        tokio::select! {
            result = &mut first => result,
            result = &mut second => result,
        }
    })
    .await;
    assert!(
        early.is_err(),
        "a stop returned while the reassembly task ran: {early:?}"
    );
    assert!(table.upgrade().is_some(), "the task still runs");
    release.send(()).unwrap();
    let (first, second) = timeout(WAIT, async { tokio::join!(first, second) })
        .await
        .expect("the stops end once the task has");
    first.unwrap();
    second.unwrap();
    assert!(table.upgrade().is_none(), "the table went with the task");
    assert!(lab.table().is_none(), "and its slot");
}
