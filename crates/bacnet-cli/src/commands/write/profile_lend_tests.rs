//! A one-shot write's desk outlives its transport (#2979): the write has
//! it on loan, which goes back into the profile on any path, so the
//! profile's locks are let go only with the command line, after `main`'s
//! `run` has stopped the client, even when the write failed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_client::client::BACnetClient;
use bacnet_tool::safety::lock::{alone, lock};
use bacnet_transport::test_transport::TestTransport;

use super::*;
use crate::output::OutputFormat;

/// Whether `dir`'s profile is held to itself and its ledger locked, each
/// probe let go at once.
fn held(dir: &std::path::Path) -> (bool, bool) {
    (alone(dir).is_err(), lock(dir, "probe").is_err())
}

/// A write that fails (no device answers its read) is stopped by `run`
/// with its desk, and the profile's locks, still held; they stay held
/// until the command line drops.
#[tokio::test(start_paused = true)]
async fn a_failed_write_lets_the_profile_go_only_after_its_client_stopped() {
    let session = Safety::default();
    let store = store(true, session.clone(), session);
    let mut cli = parsed(WRITE);
    let root = store.path().to_owned();
    load(&mut cli, || Ok(Store::new(root)), "ops".into()).unwrap();
    let dir = (cli.write_profile.as_ref()).unwrap().workspace.dir.clone();
    assert_eq!(held(&dir), (true, true), "the guard took the profile");

    let at_stop = Arc::new(AtomicBool::new(false));
    let (seen, probed) = (Arc::clone(&at_stop), dir.clone());
    let transport = TestTransport::builder()
        .before_stop(move || {
            seen.store(held(&probed) == (true, true), Ordering::SeqCst);
            async { Ok(()) }
        })
        .build();
    let client = BACnetClient::generic_builder()
        .transport(transport)
        .apdu_timeout_ms(500)
        .build()
        .await
        .unwrap();
    let ran = crate::run(client, &cli, OutputFormat::Json).await;
    assert!(ran.is_err(), "nothing answers the write's read");
    assert!(
        at_stop.load(Ordering::SeqCst),
        "held while the client stopped"
    );
    assert_eq!(
        held(&dir),
        (true, true),
        "held until the command line drops"
    );

    drop(cli);
    assert_eq!(held(&dir), (false, false));
}
