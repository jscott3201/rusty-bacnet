//! Plan grants (#2068, acceptance 8): writes a person approved in advance
//! run without a prompt, each audited as approved by the plan, up to the
//! plan's budget; a write outside the plan is refused.

use std::time::Duration;

use bacnet_tool::safety::ledger::{Ledger, State};
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::primitives::PropertyValue;
use serde_json::{Value, json};

use super::writes::{audit, call, meta, one, slot, writes};
use super::{LAB, Lab};
use crate::policy::{ArmMode, PlanGrant};

pub(super) fn plan(max_writes: u32) -> PlanGrant {
    PlanGrant {
        devices: vec![(LAB, LAB)],
        properties: vec![PropertyIdentifier::PRESENT_VALUE],
        priorities: (8, 16),
        max_writes,
        authorized_unix: crate::writes::unix_now(),
        expires_unix: crate::writes::unix_now() + 3_600,
        reason: Some("commissioning".into()),
    }
}

/// `grant` with its write count started in `dir`, as `bacnet mcp
/// authorize` leaves it.
pub(super) fn authorized(dir: &std::path::Path, grant: PlanGrant) -> Option<PlanGrant> {
    grant.start_budget(dir).unwrap();
    Some(grant)
}

#[tokio::test(start_paused = true)]
async fn fifty_planned_writes_run_without_prompts_and_others_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(dir.path(), plan(51));
    let mut lab = Lab::start(policy).await;
    for n in 0..50u8 {
        // Priority 8 is T2: the plan covers it, where a client can't.
        let priority = if n % 2 == 0 { 8 } else { 12 };
        let reply = call(&mut lab, "bacnet_write", one(json!(n), priority), json!({})).await;
        assert_eq!(reply["isError"], json!(false), "write {n}: {reply}");
        assert!(reply.get("inputRequests").is_none(), "no prompt");
        let body = &reply["structuredContent"];
        assert_eq!(body["approval"]["confirmed_via"], json!("plan"), "{body}");
    }
    assert_eq!(slot(&lab, 8).await, PropertyValue::Real(48.0));
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(49.0));
    let records = audit(dir.path());
    let planned: Vec<&Value> = records
        .iter()
        .filter(|r| r["event"] == "write" && r["outcome"]["result"] == "ack")
        .collect();
    assert_eq!(planned.len(), 50);
    for record in planned {
        assert_eq!(record["approved_by"], json!("plan"), "{record}");
        assert_eq!(record["plan"]["reason"], json!("commissioning"), "{record}");
    }
    // Priority 3 and Out_Of_Service are outside it; nothing is sent.
    let outside = [
        one(json!(1), 3),
        json!({ "device": LAB, "writes": [{ "object": "ao:1", "property": "out-of-service",
                                            "value": true }] }),
    ];
    for args in outside {
        let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
        assert_eq!(
            reply["structuredContent"]["reason"],
            json!("outside-plan"),
            "{reply}"
        );
    }
    assert_eq!(slot(&lab, 3).await, PropertyValue::Null);
    // The last write of the budget, then the plan is spent: with mcp_arm
    // "never" nothing else can approve.
    let reply = call(&mut lab, "bacnet_write", one(json!(7), 16), json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    let reply = call(&mut lab, "bacnet_write", one(json!(8), 16), json!({})).await;
    assert_eq!(
        reply["structuredContent"]["reason"],
        json!("not-armed"),
        "{reply}"
    );
    lab.stop().await;
}

/// A plan reaching priority 1 lets a T3 write through; priority 6 stays
/// blocked whatever the plan; a device outside the grant is refused; a
/// plan past its expiry approves nothing.
#[tokio::test(start_paused = true)]
async fn a_plans_reach_holds_on_every_side() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(
        dir.path(),
        PlanGrant {
            priorities: (1, 16),
            ..plan(10)
        },
    );
    let mut lab = Lab::start(policy).await;
    let reply = call(&mut lab, "bacnet_write", one(json!(3), 1), json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    assert_eq!(slot(&lab, 1).await, PropertyValue::Real(3.0));
    let reply = call(&mut lab, "bacnet_write", one(json!(3), 6), json!({})).await;
    assert_eq!(reply["structuredContent"]["reason"], json!("priority-6"));
    assert_eq!(slot(&lab, 6).await, PropertyValue::Null);
    // Another device the lab answers for, outside the grant.
    let other = json!({ "device": super::ALIASES.start, "writes": [
        { "object": "ao:1", "value": 1, "priority": 12 }] });
    let reply = call(&mut lab, "bacnet_write", other, json!({})).await;
    assert_eq!(reply["structuredContent"]["reason"], json!("outside-plan"));
    lab.stop().await;

    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(
        dir.path(),
        PlanGrant {
            expires_unix: crate::writes::unix_now() - 1,
            ..plan(10)
        },
    );
    let mut lab = Lab::start(policy).await;
    let reply = call(&mut lab, "bacnet_write", one(json!(3), 12), json!({})).await;
    assert_eq!(
        reply["structuredContent"]["reason"],
        json!("not-armed"),
        "{reply}"
    );
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null);
    lab.stop().await;
}

/// A planned write cancelled while its request is out still settles: the
/// ledger keeps it as applied, and the audit log has its outcome.
#[tokio::test(start_paused = true)]
async fn a_cancelled_planned_write_still_settles() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(dir.path(), plan(10));
    // The device answers each request after 400 ms: the pre-read by 400,
    // the write by about 800.
    let mut lab = Lab::start_with(policy, Duration::from_millis(400)).await;
    let params = json!({ "name": "bacnet_write", "arguments": one(json!(9), 12),
                         "_meta": meta() });
    let id = lab.agent.post("tools/call", params).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    lab.agent.cancel(id).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(slot(&lab, 12).await, PropertyValue::Real(9.0));
    let ledger = Ledger::open(dir.path()).unwrap();
    let [entry] = ledger.entries() else {
        panic!("{:?}", ledger.entries());
    };
    assert_eq!(entry.state, State::Applied, "settled, not left sending");
    let records = audit(dir.path());
    assert!(
        records
            .iter()
            .any(|r| r["event"] == "write" && r["outcome"]["result"] == "ack"),
        "{records:?}"
    );
    lab.stop().await;
}

/// A plan naming Relinquish_Default approves a write to it, which a
/// client's confirmation can't (T3 over MCP).
#[tokio::test(start_paused = true)]
async fn a_plan_may_approve_relinquish_default() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(
        dir.path(),
        PlanGrant {
            properties: vec![PropertyIdentifier::RELINQUISH_DEFAULT],
            ..plan(10)
        },
    );
    let mut lab = Lab::start(policy).await;
    let args = json!({ "device": LAB, "writes": [{ "object": "ao:1",
        "property": "relinquish-default", "value": 5 }] });
    let reply = call(&mut lab, "bacnet_write", args, json!({})).await;
    assert_eq!(reply["isError"], json!(false), "{reply}");
    assert_eq!(
        reply["structuredContent"]["approval"]["confirmed_via"],
        json!("plan")
    );
    lab.stop().await;
}

/// A plan grant that ends after the call looked, before its task takes the
/// workspace's lock: the write is refused as `plan-spent` and audited so,
/// and nothing is written (a revert in the same case returns a body that
/// leaves each entry instead).
#[tokio::test(start_paused = true)]
async fn a_plan_that_ended_before_the_task_refuses_the_write() {
    let dir = tempfile::tempdir().unwrap();
    let mut policy = writes(dir.path(), ArmMode::Never);
    policy.writes.plan = authorized(dir.path(), plan(5));
    let mut lab = Lab::start(policy).await;
    lab.agent.initialize().await;
    let ctx = std::sync::Arc::clone(lab.mcp.ctx());
    assert!(ctx.writes.plan(&ctx.policy.writes).is_some());
    let ended = std::sync::atomic::Ordering::Relaxed;
    ctx.writes.wall_offset.store(7_200, ended);
    let workspace = ctx.policy.writes.workspace.clone().unwrap();
    let args = serde_json::from_value(one(json!(42), 12)).unwrap();
    let spec = bacnet_tool::safety::WriteSpec {
        address: bacnet_ops::DeviceAddress::local(&super::LAB_MAC).unwrap(),
        device: LAB,
        object: bacnet_types::primitives::ObjectIdentifier::new(
            bacnet_types::enums::ObjectType::ANALOG_OUTPUT,
            1,
        )
        .unwrap(),
        property: PropertyIdentifier::PRESENT_VALUE,
        index: None,
        value: Some("42".into()),
        priority: Some(12),
    };
    let sending = crate::tools::write_task::sending();
    let fields = serde_json::Map::new();
    let planned =
        crate::tools::write_task::planned(ctx, workspace, vec![spec], args, fields, sending);
    let error = planned.await.unwrap_err().json();
    assert_eq!(
        (&error["error"], &error["reason"]),
        (&json!("refused"), &json!("plan-spent"))
    );
    assert_eq!(slot(&lab, 12).await, PropertyValue::Null, "not written");
    let records = audit(dir.path());
    let refused = records.iter().find(|r| r["event"] == "write").unwrap();
    assert_eq!(
        refused["outcome"]["why"]["reason"],
        json!("plan-spent"),
        "{refused}"
    );
    lab.stop().await;
}
