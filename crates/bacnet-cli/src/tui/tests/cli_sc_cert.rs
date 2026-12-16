//! `sc-cert` (#2852) against the lab device on the in-memory site, which
//! has no BACnet/SC port: a step for a person only is refused off a
//! terminal before the device is looked for; a port that isn't a BACnet/SC
//! one is read and the step recorded as not sent, with nothing asked; an
//! activation not confirmed is recorded as declined, and one confirmed by
//! the typed instance is recorded as `sending` before it goes, then with
//! its outcome. On paused time.

use std::sync::Arc;

use serde_json::{Value, json};

use super::cli_writes::{one_shot, site, workspace};
use super::writes::{LAB_MAC, audit};
use crate::commands::write::desk::open;
use crate::commands::write::sc_cert::send;
use crate::commands::write::sc_cert::tests::step;
use crate::core::guard::tier_tests::Typed;
use crate::core::guard::{Reason, Refusal};
use crate::heap::boxed;

/// ReinitializeDevice's service choice.
const REINITIALIZE_DEVICE: u8 = 20;
/// WriteProperty's.
const WRITE_PROPERTY: u8 = 15;

fn reason(error: Box<dyn std::error::Error>) -> Reason {
    error
        .downcast::<Refusal>()
        .map(|r| r.reason)
        .unwrap_or_else(|e| panic!("{e}"))
}

#[tokio::test(start_paused = true)]
async fn a_step_goes_at_a_terminal_once_recorded() {
    let dir = tempfile::tempdir().unwrap();
    let site = site().await;
    let client = Arc::new(one_shot(&site).await);
    let workspace = workspace(dir.path(), true);
    let desk = open(&workspace, "sc-cert", "ops".into()).unwrap();
    let validate = step(&["validate", "--profile", "lab", "100", "2"]);
    let activate = step(&["activate", "--profile", "lab", "100"]);

    for step in [&validate, &activate] {
        let mut piped = Typed::new(false, &[]);
        let sent = boxed(|| send(&client, &workspace, &desk, step, &mut piped)).await;
        assert_eq!(reason(sent.unwrap_err()), Reason::PersonOnly);
        assert!(piped.prompts.is_empty());
    }
    assert!(site.hub.services_to(&LAB_MAC).is_empty(), "nothing sent");

    let mut typed = Typed::new(true, &["100"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &validate, &mut typed)).await;
    let error = sent.unwrap_err().to_string();
    assert!(error.starts_with("sc-cert validate: "), "{error}");
    assert!(error.ends_with("; nothing was sent"), "{error}");
    assert!(typed.prompts.is_empty(), "not asked");

    let mut wrong = Typed::new(true, &["101"]);
    let sent = boxed(|| send(&client, &workspace, &desk, &activate, &mut wrong)).await;
    assert_eq!(reason(sent.unwrap_err()), Reason::NotConfirmed);
    let services = site.hub.services_to(&LAB_MAC);
    assert!(!services.contains(&REINITIALIZE_DEVICE), "{services:?}");
    assert!(!services.contains(&WRITE_PROPERTY), "{services:?}");

    let mut typed = Typed::new(true, &["100"]);
    let done = boxed(|| send(&client, &workspace, &desk, &activate, &mut typed))
        .await
        .unwrap();
    assert_eq!((done.device, done.step), (100, "activate"));
    assert!(
        typed.prompts[0].contains("ACTIVATE_CHANGES"),
        "{:?}",
        typed.prompts
    );
    let services = site.hub.services_to(&LAB_MAC);
    let reinits = services.iter().filter(|s| **s == REINITIALIZE_DEVICE);
    assert_eq!(reinits.count(), 1, "{services:?}");

    let records = audit(dir.path());
    let events: Vec<(&Value, &Value)> = records.iter().map(|r| (&r["event"], &r["step"])).collect();
    let (sc_cert, sending, declined) = (json!("sc-cert"), json!("sending"), json!("declined"));
    let (validated, activated) = (json!("validate"), json!("activate"));
    assert_eq!(
        events,
        [
            (&sc_cert, &validated),
            (&sc_cert, &activated),
            (&sc_cert, &validated),
            (&declined, &activated),
            (&sending, &activated),
            (&sc_cert, &activated),
        ]
    );
    let (unsent, last) = (&records[2], &records[5]);
    assert_eq!(unsent["outcome"]["result"], "not-sent", "{unsent}");
    assert_eq!(last["outcome"], done.outcome.json(), "{last}");
    assert_eq!(last["device"], 100, "{last}");
    assert!(last.get("password").is_none(), "none went: {last}");
}
