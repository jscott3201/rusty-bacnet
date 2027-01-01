//! `sc-cert stage` (#2852) against the lab device at revision 24 on the
//! in-memory site, when an Abort ends one of its two writes: an Abort never
//! says whether the device carried the write out, since the client builds
//! some itself after it has, so the File's state is not known, and the
//! audit log records `file_state` as `unknown`. On paused time.

use std::sync::Arc;

use bacnet_test_pki::{Ca, Spec};
use bacnet_types::enums::ConfirmedServiceChoice;
use serde_json::{Value, json};

use super::cli_sc_cert::sc_site;
use super::cli_writes::{one_shot, workspace};
use super::site::Quirks;
use super::writes::{LAB_MAC, audit};
use crate::commands::write::desk::open;
use crate::commands::write::sc_cert::send;
use crate::commands::write::sc_cert::tests::step;
use crate::core::guard::tier_tests::Typed;
use crate::heap::boxed;

const WRITE_PROPERTY: ConfirmedServiceChoice = ConfirmedServiceChoice::WRITE_PROPERTY;
const ATOMIC_WRITE_FILE: ConfirmedServiceChoice = ConfirmedServiceChoice::ATOMIC_WRITE_FILE;

/// A device certificate staged in port 2's operational slot on a device
/// that aborts the first `aborted` request, its File's state recorded as
/// not known: the step's outcome as recorded, and the services sent to the
/// device.
async fn staged_with_an_abort_of(aborted: ConfirmedServiceChoice) -> (Value, Vec<u8>) {
    let dir = tempfile::tempdir().unwrap();
    let quirks = Quirks {
        abort_first: Some(aborted.to_raw()),
        ..Quirks::default()
    };
    let site = sc_site(false, quirks).await;
    let client = Arc::new(one_shot(&site).await);
    let workspace = workspace(dir.path(), true);
    let desk = open(&workspace, "sc-cert", "ops".into()).unwrap();
    let pem = dir.path().join("device.pem");
    std::fs::write(&pem, Ca::new().leaf(Spec::names(["device"])).pem()).unwrap();
    let pem = pem.to_str().unwrap();
    let stage = step(&["stage", "--profile", "lab", "100", "2", "operational", pem]);
    let mut typed = Typed::new(true, &["100"]);
    let done = boxed(|| send(&client, &workspace, &desk, &stage, &mut typed))
        .await
        .unwrap();
    assert_eq!(done.said["file_state"], "unknown", "{}", done.said);
    let records = audit(dir.path());
    let last = records.last().unwrap();
    assert_eq!(last["event"], "sc-cert", "{last}");
    assert_eq!(last["file_state"], "unknown", "{last}");
    assert_eq!(last["outcome"], done.outcome.json(), "{last}");
    let services = site.hub.services_to(&LAB_MAC);
    site.stop().await;
    (last["outcome"].clone(), services)
}

/// An Abort of File_Size 0: the File is as it was or empty, which the
/// stage can't say, and the certificate's write is not sent.
#[tokio::test(start_paused = true)]
async fn an_abort_of_file_size_leaves_the_file_unknown() {
    let (outcome, services) = staged_with_an_abort_of(WRITE_PROPERTY).await;
    assert_eq!(outcome["result"], json!("abort"), "{outcome}");
    let written = services.iter().filter(|s| **s == WRITE_PROPERTY.to_raw());
    assert_eq!(written.count(), 1, "{services:?}");
    assert!(
        !services.contains(&ATOMIC_WRITE_FILE.to_raw()),
        "{services:?}"
    );
}

/// An Abort of the certificate's write after the device took File_Size 0:
/// the File is empty or holds the certificate, which the stage can't say.
#[tokio::test(start_paused = true)]
async fn an_abort_of_the_certificate_leaves_the_file_unknown() {
    let (outcome, services) = staged_with_an_abort_of(ATOMIC_WRITE_FILE).await;
    assert_eq!(outcome["result"], json!("abort"), "{outcome}");
    for service in [WRITE_PROPERTY, ATOMIC_WRITE_FILE] {
        let sent = services.iter().filter(|s| **s == service.to_raw());
        assert_eq!(sent.count(), 1, "{services:?}");
    }
}
