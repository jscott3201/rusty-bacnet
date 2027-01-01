//! A revert reads its target first (#2968), against the scripted device,
//! which keeps AO:1's priority slots: a slot another commander took after
//! our write is left (read, not written, the entry kept and the outcome
//! saying why); a slot that holds our write, or already the old value, is
//! put back.

use super::*;

const SEVEN: &[u8] = &[0x44, 0x40, 0xE0, 0, 0];

/// Slot 12 at A holding `value`, as a commander there left it.
fn hold(lab: &Lab, value: &[u8]) {
    let mut slots = slots_at(&lab.slots, &A);
    slots[11] = value.to_vec();
    lab.slots.lock().unwrap().insert(A.to_vec(), slots);
}

/// Our write of 5 at priority 12 to AO:1 at A, with the device known there.
async fn ours(desk: &mut Desk, lab: &Lab) {
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let specs = [spec(at(&A))];
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
        .await
        .unwrap();
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack);
}

/// An operator commands slot 12 after our write: reverting all reads the
/// slot, finds the operator's 7 there, and leaves it (no WriteProperty);
/// the entry stays, its outcome says it changed since, and the audit log
/// records that revert as not sent. Once the slot holds our 5 again, the
/// revert relinquishes it.
#[tokio::test(start_paused = true)]
async fn a_slot_another_commander_took_since_is_not_relinquished() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    ours(&mut desk, &lab).await;
    hold(&lab, SEVEN);
    lab.sent.clear();

    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    let [Undone { entry, outcome, .. }] = done.as_slice() else {
        panic!("{done:?}");
    };
    assert_eq!(*outcome, Outcome::NotSent(CHANGED.into()));
    let rp = ConfirmedServiceChoice::READ_PROPERTY;
    assert_eq!(requests(&lab.sent), [(rp, A.to_vec())], "read, not written");
    assert_eq!(
        slots_at(&lab.slots, &A)[11],
        SEVEN,
        "the operator's command"
    );
    assert_eq!(
        desk.entries(),
        std::slice::from_ref(entry),
        "the entry stays"
    );
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "revert", "{last}");
    assert_eq!(last["outcome"]["result"], "not-sent", "{last}");

    hold(&lab, &entry.written.bytes);
    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
    assert_eq!(slots_at(&lab.slots, &A)[11], [0x00], "relinquished");
    assert!(desk.entries().is_empty());
}

/// A slot already back at the old value (the write timed out and never
/// took, say) is put back all the same: writing the old value again
/// changes nothing, and the entry closes.
#[tokio::test(start_paused = true)]
async fn a_slot_already_at_the_old_value_is_put_back() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    ours(&mut desk, &lab).await;
    hold(&lab, &[0x00]);
    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
    assert!(desk.entries().is_empty());
}

/// A read first that fails sends nothing (#2968): with the device's error,
/// and with no answer at all, the revert reads once, writes nothing, and
/// leaves the entry, saying it wasn't read.
#[tokio::test(start_paused = true)]
async fn a_read_first_that_fails_sends_nothing() {
    // One slot kept: the device answers the read with an error; none: it
    // doesn't answer.
    for slots in [vec![vec![0x00]], Vec::new()] {
        let dir = tempfile::tempdir().unwrap();
        let lab = lab().await;
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        ours(&mut desk, &lab).await;
        lab.slots.lock().unwrap().insert(A.to_vec(), slots.clone());
        lab.sent.clear();
        let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
        assert!(
            matches!(&done[0].outcome, Outcome::NotSent(why) if why.starts_with("not read first")),
            "{done:?}"
        );
        let rp = ConfirmedServiceChoice::READ_PROPERTY;
        assert_eq!(requests(&lab.sent), [(rp, A.to_vec())], "read, not written");
        assert_eq!(desk.entries().len(), 1, "kept");
    }
}

/// A slot that can't be read first isn't written: a Priority_Array that
/// isn't sixteen values leaves the entry, saying so.
#[tokio::test(start_paused = true)]
async fn a_slot_that_cannot_be_read_first_is_left() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    ours(&mut desk, &lab).await;
    let mut short = slots_at(&lab.slots, &A);
    short.pop();
    lab.slots.lock().unwrap().insert(A.to_vec(), short);
    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    assert!(
        matches!(&done[0].outcome, Outcome::NotSent(why) if why.contains("isn't 16 values")),
        "{done:?}"
    );
    assert_eq!(desk.entries().len(), 1, "kept");
}

/// The write of a revert is a request of its own beside the read: it goes
/// by the rate too, and the device is held between the two.
#[tokio::test(start_paused = true)]
async fn a_revert_writes_by_the_rate_after_its_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = lab().await;
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
    ours(&mut desk, &lab).await;
    lab.rate = RequestLimits::new(1);
    lab.sent.clear();
    let from = tokio::time::Instant::now();
    let revert = desk.revert(&lab.client, &lab.rate, &Armed, |_| true);
    let other = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        let _turn = lab.rate.turn(&at(&A)).await.unwrap();
        from.elapsed().as_secs()
    };
    let (done, other) = tokio::join!(revert, other);
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
    let (rp, wp) = (
        ConfirmedServiceChoice::READ_PROPERTY,
        ConfirmedServiceChoice::WRITE_PROPERTY,
    );
    assert_eq!(requests(&lab.sent), [(rp, A.to_vec()), (wp, A.to_vec())]);
    // The read at once, the write a second later, and then the other.
    assert_eq!(other, 2);
}

/// A lab where the entry's device 7 and its neighbour, device 8, are: on
/// this network, or on one behind a router at A. The desk has our write to
/// device 7 there.
async fn written(desk: &mut Desk, routed: bool) -> (Lab, [DeviceAddress; 2]) {
    let lab = lab().await;
    let places = match routed {
        true => [5, 6].map(|mac| DeviceAddress::new(2, &[mac]).unwrap()),
        false => [at(&A), at(&B)],
    };
    for (instance, place) in [(DEVICE, &places[0]), (8, &places[1])] {
        is_at(&lab, instance, place).await;
    }
    let specs = [spec(places[0].clone())];
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &specs, false, false)
        .await
        .unwrap();
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack);
    lab.sent.clear();
    (lab, places)
}

/// Device `instance` announces itself at `place`.
async fn is_at(lab: &Lab, instance: u32, place: &DeviceAddress) {
    if place.is_local() {
        return lab.client.add_device(instance, place.mac()).await.unwrap();
    }
    let device = bacnet_client::discovery::RoutedDeviceConfig {
        instance,
        router_mac: A.to_vec(),
        remote_network: place.network(),
        remote_mac: place.mac().to_vec(),
        max_apdu_length: 1476,
        segmentation_supported: bacnet_types::enums::Segmentation::NO_SEGMENTATION,
        max_segments_accepted: None,
    };
    lab.client.add_routed_device(device).await.unwrap();
}

/// The address becomes another device's while the write of a revert waits
/// for its place, the read having passed: it isn't sent, and says why.
#[tokio::test(start_paused = true)]
async fn a_revert_isnt_written_once_its_address_is_anothers() {
    for routed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let (mut lab, [device, _]) = written(&mut desk, routed).await;
        lab.rate = RequestLimits::new(1);
        let moved = async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            assert_eq!(requests(&lab.sent).len(), 1, "the read");
            is_at(&lab, 99, &device).await;
        };
        let revert = desk.revert(&lab.client, &lab.rate, &Armed, |_| true);
        let (done, ()) = tokio::join!(revert, moved);
        let Outcome::NotSent(why) = &done[0].outcome else {
            panic!("{routed}: {done:?}");
        };
        assert!(why.contains("99"), "{why}");
        let rp = ConfirmedServiceChoice::READ_PROPERTY;
        assert_eq!(requests(&lab.sent), [(rp, A.to_vec())], "read, not written");
        assert_eq!(desk.entries().len(), 1, "kept");
        // The turn went back.
        drop(lab.rate.turn(&device).await.unwrap());
    }
}

/// The address becomes another device's while the record of the write waits
/// for another front end's hold on the audit log: the write isn't sent
/// either, and the records after it say so.
#[tokio::test(start_paused = true)]
async fn a_revert_isnt_written_once_its_address_is_anothers_by_its_record() {
    use crate::safety::audit;
    use std::sync::atomic::{AtomicBool, Ordering};
    for routed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let (lab, [device, _]) = written(&mut desk, routed).await;
        let held = crate::safety::lock::open(&dir.path().join(audit::LOCK)).unwrap();
        std::fs::File::lock(&held).unwrap();
        let recording = std::sync::Arc::new(AtomicBool::new(false));
        let records = std::sync::Arc::clone(&recording);
        audit::testing::fail_records(move |event| {
            records.fetch_or(event == "sending", Ordering::Relaxed);
            false
        });
        let moved = async {
            while !recording.load(Ordering::Relaxed) {
                tokio::task::yield_now().await;
            }
            is_at(&lab, 99, &device).await;
            std::fs::File::unlock(&held).unwrap();
        };
        let revert = desk.revert(&lab.client, &lab.rate, &Armed, |_| true);
        let (done, ()) = tokio::join!(revert, moved);
        audit::testing::write_records();
        let Outcome::NotSent(why) = &done[0].outcome else {
            panic!("{routed}: {done:?}");
        };
        assert!(why.contains("99"), "{why}");
        assert_eq!(done[0].audit, None);
        let rp = ConfirmedServiceChoice::READ_PROPERTY;
        assert_eq!(requests(&lab.sent), [(rp, A.to_vec())], "read, not written");
        assert_eq!(desk.entries().len(), 1, "kept");
        let log = std::fs::read_to_string(dir.path().join(audit::FILE)).unwrap();
        let records = log.lines().rev().take(2).collect::<Vec<_>>();
        assert!(records[1].contains("sending"), "{log}");
        assert!(records[0].contains("not-sent"), "{log}");
        // The turn went back.
        drop(lab.rate.turn(&device).await.unwrap());
    }
}

/// Another request to the network that waits as the revert reads goes after
/// its write, and not between the two, though that waits for the rate and
/// for a token of the caller's: it may take long, and what the read showed
/// would be old.
#[tokio::test(start_paused = true)]
async fn nothing_goes_between_the_read_of_a_revert_and_its_write() {
    use bacnet_ops::limits::{Account, TokenBucket, charged};
    for tokens in [0, 1] {
        let dir = tempfile::tempdir().unwrap();
        let mut desk = Desk::open(Some(dir.path()), context(), Origin::default());
        let (mut lab, [_, neighbour]) = written(&mut desk, true).await;
        lab.rate = RequestLimits::new(10);
        let bucket = std::sync::Arc::new(TokenBucket::new(tokens, 1));
        let account = std::sync::Arc::new(Account::new(Some(bucket)));
        let revert = desk.revert(&lab.client, &lab.rate, &Armed, |_| true);
        let other = async {
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
            let _turn = lab.rate.turn(&neighbour).await.unwrap();
            let sent = requests(&lab.sent).into_iter();
            sent.map(|(service, _)| service).collect::<Vec<_>>()
        };
        let (done, sent) = tokio::join!(charged(account, revert), other);
        assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
        let pair = [
            ConfirmedServiceChoice::READ_PROPERTY,
            ConfirmedServiceChoice::WRITE_PROPERTY,
        ];
        assert_eq!(sent, pair, "{tokens}");
    }
}
