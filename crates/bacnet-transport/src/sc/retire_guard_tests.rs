//! A retire that finds stop's Disconnecting under the connection lock does
//! nothing (#2852). On a multi-thread runtime stop can begin between the
//! receive loop's check of the state and the retire's lock; the hook in
//! `recovery::give_up` holds the retire at that point, so the test takes
//! stop's step there every time.
use std::time::Duration;

use bacnet_test_pki::{Ca, Spec};
use bacnet_types::sc_port::{ScPortCertificatePems, ScPortChanges};
use bacnet_types::sync::MutexExt;

use crate::port::TransportPort;
use crate::sc::close_test_support::recorder;
use crate::sc::data_attribute_tests::hub_accept;
use crate::sc::recovery::hook;
use crate::sc::{ScConnectionState, ScTransport};

/// An activation's sweep reaches the retire, stop's Disconnect-Request
/// goes out before the retire takes the lock, and the retire then leaves
/// the state as stop set it: no close, no Disconnected over stop's
/// Disconnecting.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sweep_that_finds_stop_under_the_lock_leaves_it_alone() {
    let ca = Ca::new();
    let node = ca.leaf(Spec::names(["node"]));
    let tls = crate::sc_tls::ScNodeTlsConfig::from_der(
        vec![ca.der()],
        vec![node.der()],
        node.key().der(),
    );
    let port = crate::sc_tls::ScPortTls::new(tls.unwrap());
    let (socket, probe) = recorder();
    let mut transport = ScTransport::new(socket, [0x01; 6]).with_device_uuid([1; 16]);
    *transport.observer.port_tls.locked() = Some(port.clone());
    let (started, ()) = tokio::join!(transport.start(), hub_accept(&probe.hub, [0x10; 6]));
    let _rx = started.unwrap();
    let conn = transport.connection.clone().unwrap();

    let (reached, decided) = hook::watch(&conn);
    let held = conn.lock().await;
    let renewed = ca.certify(node.key(), Spec::names(["node"]));
    let mut changes = ScPortChanges::default();
    changes.certificates = Some(ScPortCertificatePems::new(
        renewed.pem().into_bytes(),
        [ca.pem().into_bytes(), Vec::new()],
    ));
    let built = Default::default();
    port.prepare(&changes, built).unwrap().swap().unwrap().run();
    tokio::time::timeout(Duration::from_secs(5), reached)
        .await
        .expect("the sweep never reached the retire")
        .unwrap();
    // Stop's step, as `say_goodbye_to_hub` takes it under the lock.
    let mut held = held;
    held.state = ScConnectionState::Disconnecting;
    transport.state_tx.send_replace(held.state);
    drop(held);

    let gave_up = tokio::time::timeout(Duration::from_secs(5), decided)
        .await
        .expect("the retire never decided")
        .unwrap();
    assert!(!gave_up, "the retire overwrote stop's Disconnecting");
    assert_eq!(conn.lock().await.state, ScConnectionState::Disconnecting);
    assert!(probe.closes().is_empty(), "{:?}", probe.closes());
}
