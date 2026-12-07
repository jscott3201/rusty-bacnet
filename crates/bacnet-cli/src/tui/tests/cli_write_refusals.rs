//! What a one-shot `write` or `writem` refuses once it has planned, and
//! what it records when it can't plan (#2979), against the lab device on
//! the in-memory site: a write for a person only goes after the typed
//! instance at a terminal alone (maintainer decision, 2026-12-07), a write
//! the planner refuses is a refusal, and a failed read is an error. Each
//! is in the audit log. On paused time.

use bacnet_objects::command::CommandObject;
use bacnet_ops::DeviceAddress;
use bacnet_tool::safety::Tier;
use bacnet_types::enums::ObjectType;
use bacnet_types::primitives::ObjectIdentifier;
use serde_json::Value;

use super::cli_writes::{av1, one_shot, pv, records, refusal, request, sent_to, workspace, wrote};
use super::site::{ClientLimits, Server, Site};
use super::writes::{LAB, writes_sent};
use crate::core::guard::Reason;
use crate::core::guard::tier_tests::Typed;
use crate::destination::Destination;

/// The lab site, its device with a Command object, Command:1.
async fn with_command() -> Site {
    let mut db = super::lab::lab_database(LAB);
    db.add(Box::new(CommandObject::new(1, "Night Mode").unwrap()))
        .unwrap();
    let server = Server {
        database: Some(db),
        ..Server::bare(100, LAB)
    };
    Site::start_with(vec![server], ClientLimits::default()).await
}

fn command1() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::COMMAND, 1).unwrap()
}

/// A Command object's Present_Value is for a person only: off a terminal
/// it is refused, naming the property and the terminal, even with
/// `--accept-tier t3`, and so is a batch holding it; nothing is written
/// and the refusal is audited. At a terminal `--accept-tier t3` doesn't
/// skip the question: it goes once the instance is typed.
#[tokio::test(start_paused = true)]
async fn a_write_for_a_person_only_goes_at_a_terminal_alone() {
    let dir = tempfile::tempdir().unwrap();
    let site = with_command().await;
    let client = one_shot(&site).await;
    let alone = || vec![pv(command1(), "0", None)];
    let batch = || vec![pv(av1(), "7", None), pv(command1(), "0", None)];
    for writes in [alone(), batch()] {
        let mut piped = Typed::new(false, &[]);
        let asked = request(writes, Some(Tier::T3), true);
        let refused = refusal(wrote(&client, dir.path(), false, asked, &mut piped).await);
        assert_eq!(refused.reason, Reason::PersonOnly);
        assert_eq!(refused.tier.as_deref(), Some("T3"));
        let message = &refused.message;
        assert!(
            message.contains("present-value is for a person only"),
            "{message}"
        );
        assert!(message.contains("at a terminal"), "{message}");
        assert!(piped.prompts.is_empty(), "nothing asked");
    }
    assert_eq!(writes_sent(&site), 0);
    let refused = records(dir.path(), "write");
    let reasons: Vec<_> = refused
        .iter()
        .map(|r| &r["outcome"]["why"]["reason"])
        .collect();
    assert_eq!(reasons, ["person-only", "person-only"], "{refused:?}");

    // The lab device's instance, as typed.
    const INSTANCE: &str = "100";
    assert_eq!(INSTANCE, LAB.to_string());
    let mut wrong = Typed::new(true, &["y"]);
    let asked = request(alone(), Some(Tier::T3), false);
    let refused = refusal(wrote(&client, dir.path(), false, asked, &mut wrong).await);
    assert_eq!(refused.reason, Reason::NotConfirmed);
    assert_eq!(writes_sent(&site), 0);
    let mut typed = Typed::new(true, &[INSTANCE]);
    let asked = request(alone(), Some(Tier::T3), false);
    let done = wrote(&client, dir.path(), false, asked, &mut typed).await;
    assert_eq!(done.unwrap().tier, Tier::T3);
    assert_eq!(typed.prompts.len(), 1, "asked, --accept-tier t3 or not");
    assert_eq!(writes_sent(&site), 1);
    client.stop().await.unwrap();
    site.stop().await;
}

/// A write the planner refuses (a relinquish of a Present_Value with no
/// priority array, or a writem naming one property twice) is a refusal,
/// audited, with nothing written.
#[tokio::test(start_paused = true)]
async fn a_write_the_planner_refuses_is_a_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let site = with_command().await;
    let client = one_shot(&site).await;
    let ai1 = ObjectIdentifier::new(ObjectType::ANALOG_INPUT, 1).unwrap();
    let mut piped = Typed::new(false, &[]);
    let asked = request(vec![pv(ai1, "null", None)], Some(Tier::T3), false);
    let refused = refusal(wrote(&client, dir.path(), false, asked, &mut piped).await);
    assert_eq!(refused.reason, Reason::Blocked);
    assert!(
        refused.message.contains("commandable"),
        "{}",
        refused.message
    );
    let twice = vec![pv(av1(), "7", None), pv(av1(), "8", None)];
    let asked = request(twice, Some(Tier::T3), false);
    let refused = refusal(wrote(&client, dir.path(), false, asked, &mut piped).await);
    assert_eq!(refused.reason, Reason::Blocked);
    assert!(
        refused.message.contains("appears twice"),
        "{}",
        refused.message
    );
    assert_eq!(writes_sent(&site), 0);
    let records = records(dir.path(), "write");
    assert_eq!(records.len(), 2, "{records:?}");
    for record in records {
        assert_eq!(record["outcome"]["why"]["reason"], "blocked", "{record}");
        assert_eq!(record["device"], LAB, "{record}");
    }
    client.stop().await.unwrap();
    site.stop().await;
}

/// A device that doesn't answer at the target's address: reading which
/// device it is fails, or, with its instance given, reading the target
/// before the plan (`Unplanned::Unread`). Either is an error, not a
/// refusal, recorded in the audit log as not sent, the second naming the
/// device.
#[tokio::test(start_paused = true)]
async fn a_failed_read_is_an_error_recorded_as_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let site = with_command().await;
    let client = one_shot(&site).await;
    let nobody = Destination {
        address: DeviceAddress::local(&[10, 0, 0, 99, 0xBA, 0xC0]).unwrap(),
        instance: None,
    };
    let mut piped = Typed::new(false, &[]);
    let asked = request(vec![pv(av1(), "7", None)], None, false);
    let failed = sent_to(
        &client,
        &workspace(dir.path(), false),
        nobody,
        asked,
        &mut piped,
    )
    .await;
    let error = failed.expect_err("nothing answers there");
    assert!(
        error
            .downcast_ref::<crate::core::guard::Refusal>()
            .is_none(),
        "{error}"
    );
    assert!(error.to_string().contains("nothing was written"), "{error}");
    let [record] = <[_; 1]>::try_from(records(dir.path(), "write")).unwrap();
    assert_eq!(record["outcome"]["result"], "not-sent", "{record}");
    assert_eq!(record["device"], Value::Null, "{record}");

    let known = Destination {
        address: DeviceAddress::local(&[10, 0, 0, 99, 0xBA, 0xC0]).unwrap(),
        instance: Some(LAB),
    };
    let asked = request(vec![pv(av1(), "7", None)], None, false);
    let workspace = workspace(dir.path(), false);
    let failed = sent_to(&client, &workspace, known, asked, &mut piped).await;
    let error = failed.expect_err("the target can't be read");
    let refusal = error.downcast_ref::<crate::core::guard::Refusal>();
    assert!(refusal.is_none(), "{error}");
    assert!(
        error.to_string().ends_with("; nothing was written"),
        "{error}"
    );
    let records = records(dir.path(), "write");
    let record = records.last().unwrap();
    assert_eq!(record["outcome"]["result"], "not-sent", "{record}");
    assert_eq!(record["device"], LAB, "{record}");
    assert_eq!(writes_sent(&site), 0);
    client.stop().await.unwrap();
    site.stop().await;
}
