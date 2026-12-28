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
