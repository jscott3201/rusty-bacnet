//! An audit log that can't be written (#2969): a write from the TUI, or from
//! the one-shot CLI, whose `sending` record fails isn't sent and leaves no
//! ledger entry; one sent whose outcome can't be recorded says so, in the
//! result view, the flash and the CLI's error, and a quit waits for the
//! person to have read it. `:dcc` and `:reinit` need that first record too.
//! The records fail through the log's own seam, on paused time.

use bacnet_tool::safety::audit::testing::{fail_records, write_records};
use bacnet_tool::safety::desk::Sent;
use bacnet_types::enums::ConfirmedServiceChoice;
use bacnet_types::primitives::PropertyValue;
use ratatui::crossterm::event::KeyCode;

use super::cli_writes::{one_shot, pv, request, site, wrote};
use super::device_mgmt;
use super::site::Server;
use super::writes::*;
use super::writes_app::{light_and_heavy, revert_on_the_way_out, shown_modal};
use super::*;
use crate::core::guard::tier_tests::Typed;
use crate::tui::app::safety::Modal;
use crate::tui::profile::Safety;
use crate::tui::safety::ledger::Ledger;
use crate::tui::safety::{Outcome, SafetyEvent};

/// Confirm 42 at priority 8 on the lab's AO:1, and wait for the result.
async fn confirm_42(site: &mut super::site::Site) {
    write(site, "42", "8").await;
    site.press(KeyCode::Char('y')).await;
    finished(site).await;
}

/// A confirmed write the log can't record first: nothing goes, the slot and
/// the ledger stay empty, and the result view says why.
#[tokio::test(start_paused = true)]
async fn a_confirmed_write_not_recorded_first_is_not_sent() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = lab(dir.path(), Safety::default(), Server::lab(100, LAB)).await;
    arm(&mut site).await;
    fail_records(|event| event == "sending");
    confirm_42(&mut site).await;
    write_records();
    let [Outcome::NotSent(why)] = &outcomes(&site.app)[..] else {
        panic!("{:?}", outcomes(&site.app));
    };
    assert!(why.contains("could not be recorded first"), "{why}");
    assert_eq!(writes_sent(&site), 0);
    assert_eq!(slot(&site, 8).await, PropertyValue::Null);
    assert!(site.app.safety.ledger.is_empty());
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());
    site.stop().await;
}

/// A write sent whose outcome the log can't record is acknowledged, in the
/// ledger, and shown as missing from the log.
#[tokio::test(start_paused = true)]
async fn a_result_says_its_audit_record_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let mut site = lab(dir.path(), Safety::default(), Server::lab(100, LAB)).await;
    arm(&mut site).await;
    fail_records(|event| event == "write");
    confirm_42(&mut site).await;
    write_records();
    assert_eq!(outcomes(&site.app), [Outcome::Ack]);
    assert_eq!(slot(&site, 8).await, PropertyValue::Real(42.0));
    assert_eq!(site.app.safety.ledger.len(), 1);
    let shown = screen(&mut site.app, 120, 40);
    assert!(shown.contains("acknowledged"), "{shown}");
    assert!(shown.contains("not recorded in the audit log: "), "{shown}");
    site.stop().await;
}

/// `:dcc` and `:reinit` change a device that can't be put back, so each is
/// held to the same record: with no `sending` one it isn't sent and says
/// why. Once the log takes it, that record is there before the outcome, its
/// password redacted.
#[tokio::test(start_paused = true)]
async fn dcc_and_reinit_not_recorded_first_are_not_sent() {
    use ConfirmedServiceChoice as Service;
    for (line, event, service) in [
        (
            "dcc disable-initiation 30",
            "dcc",
            Service::DEVICE_COMMUNICATION_CONTROL,
        ),
        ("reinit warmstart", "reinit", Service::REINITIALIZE_DEVICE),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let mut site = device_mgmt::site(dir.path(), device_mgmt::DANGEROUS).await;
        arm(&mut site).await;
        fail_records(|event| event == "sending");
        device_mgmt::start(&mut site, line, device_mgmt::PASSWORD).await;
        device_mgmt::confirm(&mut site).await;
        write_records();
        let [Outcome::NotSent(why)] = &outcomes(&site.app)[..] else {
            panic!("{line}: {:?}", outcomes(&site.app));
        };
        assert!(why.contains("could not be recorded first"), "{why}");
        assert!(device_mgmt::bodies(&site, service).is_empty(), "{line}");
        let last = audit(dir.path()).pop().unwrap();
        assert_eq!(last["event"], event);
        assert_eq!(last["outcome"]["result"], "not-sent");

        site.press(KeyCode::Esc).await;
        device_mgmt::start(&mut site, line, device_mgmt::PASSWORD).await;
        device_mgmt::confirm(&mut site).await;
        assert_eq!(outcomes(&site.app), [Outcome::Ack], "{line}");
        assert_eq!(device_mgmt::bodies(&site, service).len(), 1, "{line}");
        let records = audit(dir.path());
        let [.., sending, outcome] = &records[..] else {
            panic!("{records:?}");
        };
        assert_eq!(sending["event"], "sending");
        assert_eq!(sending["service"], outcome["service"]);
        assert_eq!(sending["params"]["password"], "[redacted]");
        assert_eq!(outcome["event"], event);
        assert_eq!(outcome["outcome"]["result"], "ack");
        site.stop().await;
    }
}

/// The one-shot CLI writes on the same desk: not recorded first, its write
/// isn't sent, and the result it prints as its error says why; sent and not
/// recorded, the result carries why.
#[tokio::test(start_paused = true)]
async fn a_one_shot_write_is_held_to_the_same_record() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = one_shot(&site).await;
    let write = || request(vec![pv(ao1(), "42", Some(12))], None, false);

    fail_records(|event| event == "sending");
    let done = wrote(
        &client,
        dir.path(),
        false,
        write(),
        &mut Typed::new(false, &[]),
    )
    .await;
    write_records();
    let [sent] = &done.unwrap().sent[..] else {
        panic!("one write");
    };
    let line = sent.describe();
    assert!(
        line.starts_with("not sent: it could not be recorded first: "),
        "{line}"
    );
    assert_eq!(writes_sent(&site), 0);
    assert!(Ledger::open(dir.path()).unwrap().entries().is_empty());

    fail_records(|event| event == "write");
    let done = wrote(
        &client,
        dir.path(),
        false,
        write(),
        &mut Typed::new(false, &[]),
    )
    .await;
    write_records();
    let [sent] = &done.unwrap().sent[..] else {
        panic!("one write");
    };
    assert_eq!(sent.outcome, Outcome::Ack);
    assert!(sent.audit.is_some() && sent.entry.is_some(), "{sent:?}");
    client.stop().await.unwrap();
    site.stop().await;
}

/// A revert on the way out that put everything back quits the TUI, unless
/// the audit log doesn't hold it: then the ledger's dialog says so first.
#[test]
fn a_quit_waits_to_say_a_revert_is_not_recorded() {
    for audit in [None, Some("cannot write the audit log: full".to_string())] {
        let mut app = connected_app();
        let (light, _) = light_and_heavy();
        let label = light.label();
        let req = revert_on_the_way_out(&mut app, vec![light]).expect("a light revert goes");
        let left: Vec<Sent> = audit
            .iter()
            .map(|why| Sent {
                label: label.clone(),
                outcome: Outcome::Ack,
                entry: None,
                audit: Some(why.clone()),
            })
            .collect();
        let reverted = SafetyEvent::Reverted {
            req,
            failed: 0,
            left,
        };
        worker(&mut app, WorkerEvent::Safety(reverted));
        assert_eq!(app.quit, audit.is_none());
        if let Some(why) = audit {
            let Some(Modal::Ledger {
                notice: Some(notice),
                ..
            }) = shown_modal(&app)
            else {
                panic!("{:?}", shown_modal(&app));
            };
            let line = format!("{label}: acknowledged; not recorded in the audit log: {why}");
            assert!(notice.ends_with(&line), "{notice}");
        }
    }
}
