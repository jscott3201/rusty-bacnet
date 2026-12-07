//! Each writer's own ledger entries (#2988), against the scripted device:
//! the person commands a slot, an agent the desk is lent to commands it
//! after them, and the person's revert waits for the agent's, with nothing
//! sent.

use super::*;

/// Present_Value `value` (text) at priority 12 on AO:1 at A, by the desk's
/// writer now; asserts it was applied.
async fn command(desk: &mut Desk, lab: &Lab, value: &str) {
    let mut spec = spec(at(&A));
    spec.value = Some(value.into());
    let preview = desk
        .prepare(&lab.client, &lab.rate, &Armed, &[spec], false, false)
        .await
        .unwrap();
    let done = desk.commit(&lab.client, &lab.rate, &Armed, &preview).await;
    assert_eq!(done[0].outcome, Outcome::Ack, "{done:?}");
}

/// The issue's case: the person writes 5, an agent then writes 7 to the
/// same slot. Two entries, the agent's over the person's 5. The person's
/// revert is left with nothing sent (not even a read), naming the agent
/// and its entry, and is audited as not sent; the slot keeps the agent's
/// 7. Once the agent's revert puts the 5 back, the person's relinquishes.
#[tokio::test(start_paused = true)]
async fn a_revert_waits_for_another_writers_later_change() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::tui());
    command(&mut desk, &lab, "5").await;
    desk.set_origin(Origin::mcp("agent"));
    command(&mut desk, &lab, "7").await;
    desk.set_origin(Origin::tui());
    let [mine, theirs] = desk.entries().try_into().unwrap();
    assert_eq!(
        (&mine.origin, &theirs.origin),
        (&Origin::tui(), &Origin::mcp("agent"))
    );
    assert_eq!(
        theirs.before.as_ref(),
        Some(&mine.written),
        "found the person's 5"
    );
    let seven = theirs.written.bytes.clone();
    lab.sent.clear();

    let done = desk
        .revert(&lab.client, &lab.rate, &Armed, |e| e.id == mine.id)
        .await;
    let [(_, Outcome::NotSent(why))] = done.as_slice() else {
        panic!("{done:?}");
    };
    assert!(why.starts_with(OVERTAKEN), "{why}");
    let named = format!(
        "MCP principal \"agent\" wrote {} at {} after this change (ledger entry {})",
        theirs.label(),
        theirs.address.as_ref().unwrap(),
        theirs.id
    );
    assert!(why.contains(&named), "{why}");
    assert!(lab.sent.unicasts().is_empty() && lab.sent.broadcasts().is_empty());
    assert_eq!(slots_at(&lab.slots, &A)[11], seven, "the agent's 7");
    assert_eq!(desk.entries(), [mine.clone(), theirs.clone()], "both kept");
    let audit = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    let last: serde_json::Value = serde_json::from_str(audit.lines().last().unwrap()).unwrap();
    assert_eq!(last["event"], "revert", "{last}");
    assert_eq!(last["ledger_id"], mine.id, "{last}");
    assert_eq!(last["outcome"]["result"], "not-sent", "{last}");

    let done = desk.revert(&lab.client, &lab.rate, &Armed, |_| true).await;
    let outcomes: Vec<(u64, &Outcome)> = done.iter().map(|(e, o)| (e.id, o)).collect();
    assert_eq!(
        outcomes,
        [(theirs.id, &Outcome::Ack), (mine.id, &Outcome::Ack)]
    );
    assert_eq!(slots_at(&lab.slots, &A)[11], [0x00], "relinquished");
    assert!(desk.entries().is_empty());
}

/// A slot is its writer's: the slot an agent commanded is another
/// commander's to the person, so relinquishing it is T2 for them and T1
/// for the agent.
#[tokio::test(start_paused = true)]
async fn relinquishing_another_writers_slot_is_another_commanders() {
    let dir = tempfile::tempdir().unwrap();
    let lab = lab().await;
    lab.client.add_device(DEVICE, &A).await.unwrap();
    let mut desk = Desk::open(Some(dir.path()), context(), Origin::mcp("agent"));
    command(&mut desk, &lab, "7").await;
    let mut relinquish = spec(at(&A));
    relinquish.value = None;
    for (writer, tier) in [(Origin::tui(), Tier::T2), (Origin::mcp("agent"), Tier::T1)] {
        desk.set_origin(writer.clone());
        let specs = std::slice::from_ref(&relinquish);
        let preview = desk
            .prepare(&lab.client, &lab.rate, &Armed, specs, false, false)
            .await
            .unwrap();
        assert_eq!(preview.gate, Gate::Allowed(tier), "{writer:?}");
    }
}
