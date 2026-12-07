//! One ledger entry per writer (#2988), over stdio: an agent's revert
//! never puts back what was there before another writer's later write.
//! Against the lab device, on paused time.

use bacnet_tool::safety::desk::OVERTAKEN;
use bacnet_tool::safety::ledger::{Ledger, Origin};
use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::Lab;
use super::reverts::{ours, pv, recorded};
use super::writes::{call, one, revert, slot, writes};
use crate::policy::ArmMode;

/// The issue's case: the agent writes 42.5 at priority 12, then the
/// person at the TUI writes 60 there (an entry of their own, over the
/// agent's value). The agent's revert, confirmed by its client, is left
/// with nothing sent, naming the person and their entry; the slot keeps
/// the person's 60, and both entries stay. Reverting all of the agent's
/// changes leaves the person's entry alone.
#[tokio::test(start_paused = true)]
async fn an_agents_revert_waits_for_a_persons_later_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    let [id] = ours(&lab, dir.path(), &[(12, 42.5)])
        .await
        .try_into()
        .unwrap();
    let persons = pv(12, 60.0, Some(42.5));
    let theirs = recorded(&lab, dir.path(), &persons, &Origin::tui()).await;
    let before = lab.sends().len();

    for args in [json!({ "entries": [id] }), json!({ "all": true })] {
        let reply = revert(&mut lab, args).await;
        let results = reply["structuredContent"]["results"].as_array().unwrap();
        let [result] = results.as_slice() else {
            panic!("{reply}");
        };
        assert_eq!(result["ledger_id"], json!(id), "{reply}");
        assert_eq!(result["applied"], json!(false), "{reply}");
        let why = result["outcome"]["why"].as_str().unwrap();
        assert!(why.starts_with(OVERTAKEN), "{why}");
        let named = format!(
            "the person at the TUI wrote this target after this change (ledger entry {theirs})"
        );
        assert!(why.contains(&named), "{why}");
    }
    assert_eq!(lab.sends().len(), before, "nothing sent");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");
    let ledger = Ledger::open(dir.path()).unwrap();
    let left: Vec<u64> = ledger.entries().iter().map(|e| e.id).collect();
    assert_eq!(left, [id, theirs], "both stay");
    lab.stop().await;
}

/// A slot is its writer's (#2988): one the person at the TUI commanded is
/// another commander's to an agent, so relinquishing it is T2 and refused
/// before anything is asked; the agent's own slot relinquishes at T1, which
/// its client is asked to confirm.
#[tokio::test(start_paused = true)]
async fn relinquishing_the_persons_slot_is_another_commanders() {
    let dir = tempfile::tempdir().unwrap();
    let mut lab = Lab::start(writes(dir.path(), ArmMode::Elicit)).await;
    lab.agent.initialize().await;
    recorded(&lab, dir.path(), &pv(12, 60.0, None), &Origin::tui()).await;
    ours(&lab, dir.path(), &[(13, 42.5)]).await;
    let theirs = call(&mut lab, "bacnet_write", one(Value::Null, 12), json!({})).await;
    let reason = &theirs["structuredContent"]["reason"];
    assert_eq!(reason, &json!("needs-verified-approver"), "{theirs}");
    let own = call(&mut lab, "bacnet_write", one(Value::Null, 13), json!({})).await;
    assert_eq!(own["resultType"], json!("input_required"), "{own}");
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(60.0), "theirs");
    lab.stop().await;
}
