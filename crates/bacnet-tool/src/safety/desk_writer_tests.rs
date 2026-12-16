//! Each writer's own ledger entries (#2988), against the scripted device:
//! the person commands a slot, an agent the desk is lent to commands it
//! after them, and the person's revert waits for the agent's, with nothing
//! sent. And which writer's desk opens while a server serves the profile
//! (#2979), the one-shot's asking for the profile before the ledger, and
//! an audit record that wasn't written, saying why.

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
    let [
        Undone {
            outcome: Outcome::NotSent(why),
            ..
        },
    ] = done.as_slice()
    else {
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
    let outcomes: Vec<(u64, &Outcome)> = done.iter().map(|d| (d.entry.id, &d.outcome)).collect();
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

/// What a refusal names for the serving marker's holder, `named` (`bacnet
/// mcp serve`) in this process: Windows can't read a locked file, so there
/// the holder goes unnamed (see `safety::lock`).
fn served_by(named: &str) -> String {
    if cfg!(windows) {
        "served by another bacnet process".into()
    } else {
        format!("served by {named} (pid {})", std::process::id())
    }
}

/// A server on the profile (`bacnet mcp serve`) holds its marker from
/// start to exit, idle or not (#2979). Meanwhile the one-shot CLI's desk is
/// refused, naming it, with no ledger, while the TUI's and the server's own
/// per-write desk open beside it as before. Once the server is gone the
/// CLI's desk opens, and keeps the profile to itself until dropped: no
/// server or TUI session starts on it meanwhile, told why (#3038).
#[test]
fn a_one_shot_desk_is_refused_while_a_server_serves_the_profile() {
    use crate::safety::FrontEnd;
    use crate::safety::lock::serving;
    let dir = tempfile::tempdir().unwrap();
    let server = serving(dir.path(), &FrontEnd::Mcp).unwrap();
    let cli = Desk::open(Some(dir.path()), context(), Origin::cli("ops"));
    let why = cli.missing().expect("refused");
    assert!(why.contains(&served_by("bacnet mcp serve")), "{why}");
    assert!(cli.ledger().is_none());
    drop(cli);
    for origin in [Origin::tui(), Origin::mcp("agent")] {
        let desk = Desk::open(Some(dir.path()), context(), origin.clone());
        assert_eq!(desk.missing(), None, "{origin:?}");
    }
    drop(server);
    let cli = Desk::open(Some(dir.path()), context(), Origin::cli("ops"));
    assert_eq!(cli.missing(), None);
    for front_end in [FrontEnd::Mcp, FrontEnd::Tui] {
        let refused = serving(dir.path(), &front_end).unwrap_err();
        let named = served_by("a one-shot bacnet write");
        assert!(refused.contains(&named), "{refused}");
    }
    drop(cli);
    serving(dir.path(), &FrontEnd::Mcp).unwrap();
}

/// The one-shot's desk asks for the profile before the ledger's lock, so
/// that one racing a server's write never holds the lock that write needs:
/// with a server on the profile and the lock held by a TUI's desk as well,
/// its refusal names the server, not the lock's holder.
#[test]
fn a_one_shot_asks_for_the_profile_before_the_ledger() {
    use crate::safety::FrontEnd;
    use crate::safety::lock::serving;
    let dir = tempfile::tempdir().unwrap();
    let server = serving(dir.path(), &FrontEnd::Mcp).unwrap();
    let tui = Desk::open(Some(dir.path()), context(), Origin::tui());
    assert_eq!(tui.missing(), None, "the TUI's desk holds the lock");
    let cli = Desk::open(Some(dir.path()), context(), Origin::cli("ops"));
    let why = cli.missing().expect("refused");
    assert!(why.contains(&served_by("bacnet mcp serve")), "{why}");
    drop((cli, tui, server));
}

/// A record that wasn't written says why: here the desk has no workspace,
/// so no audit log. With one it is written.
#[tokio::test]
async fn a_record_not_written_says_why() {
    let desk = Desk::open(None, context(), Origin::cli("ops"));
    let error = desk
        .try_record(&Armed, "write", json!({}))
        .await
        .unwrap_err();
    assert!(error.contains(NO_WORKSPACE), "{error}");
    let dir = tempfile::tempdir().unwrap();
    let desk = Desk::open(Some(dir.path()), context(), Origin::cli("ops"));
    desk.try_record(&Armed, "write", json!({})).await.unwrap();
}
