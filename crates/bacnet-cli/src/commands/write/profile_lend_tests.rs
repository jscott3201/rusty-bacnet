//! A one-shot write's desk outlives its transport (#2979): the write has
//! it on loan, which goes back into the profile on any path, so the
//! profile's locks are let go only with the command line, after `main`'s
//! `run`, or `run_bip` on B/IP, has stopped the client, even when the
//! write failed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use bacnet_client::client::BACnetClient;
use bacnet_tool::safety::FrontEnd;
use bacnet_tool::safety::lock::{lock, serving};
use bacnet_transport::test_transport::TestTransport;

use super::*;
use crate::output::OutputFormat;

/// Whether `dir`'s profile is served and its ledger locked, each probe let
/// go at once.
fn held(dir: &std::path::Path) -> (bool, bool) {
    (
        serving(dir, &FrontEnd::Tui).is_err(),
        lock(dir, "probe").is_err(),
    )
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

/// On B/IP too, a write that fails has its transport stopped before
/// `run_bip` returns: the profile's port is free at once, before anything
/// else runs on this runtime (a client dropped unstopped only aborts its
/// tasks, which hold the socket until the runtime drops them), while the
/// desk, and the profile's locks, are still held.
#[tokio::test(start_paused = true)]
async fn a_failed_write_on_bip_stops_its_transport_before_it_returns() {
    let session = Safety::default();
    let store = tempfile::tempdir().unwrap();
    let mut profile = Profile::default();
    profile.bip_mut().interface = std::net::Ipv4Addr::LOCALHOST;
    profile.bip_mut().port = 0;
    profile.safety = session.clone();
    profile.authorized_at_unix = Some(1_794_000_000);
    profile.authorized_safety = Some(session);
    Store::new(store.path().to_owned())
        .save("lab", &profile, true)
        .unwrap();
    let mut cli = parsed(WRITE);
    let root = store.path().to_owned();
    load(&mut cli, || Ok(Store::new(root)), "ops".into()).unwrap();
    let loaded = cli.write_profile.as_ref().unwrap();
    let (dir, mut args) = (loaded.workspace.dir.clone(), loaded.args.clone());
    args.timeout_ms = 500;
    let client = crate::transport::build_bip_client(&args).await.unwrap();
    let mac = client.local_mac();
    let port = u16::from_be_bytes([mac[4], mac[5]]);

    let ran = crate::run_bip(client, &cli, OutputFormat::Json).await;
    let free = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, port));
    assert!(ran.is_err(), "nothing answers the write's read");
    free.expect("the transport stopped before run_bip returned");
    assert_eq!(
        held(&dir),
        (true, true),
        "held until the command line drops"
    );
    drop(cli);
    assert_eq!(held(&dir), (false, false));
}
