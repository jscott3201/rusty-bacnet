//! Lending a hub to a Network Port (#2852): the view comes from its own
//! slot, so a call holding the hub never refuses a lend, a stopped hub is
//! not lent, and a restarted hub lends its new view.

use std::path::PathBuf;

use bacnet_test_pki::{Ca, Spec, Usage};

use super::*;

/// A hub configured with a fresh certificate from the test PKI, its files
/// in a directory of its own, removed on drop.
struct Fixture {
    hub: PyScHub,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!(
        "rusty-bacnet-hub-lend-{name}-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let ca = Ca::root(Spec::new());
    let leaf = ca.leaf(Spec::names(["localhost", "127.0.0.1"]).usage(Usage::ServerAuth));
    let write = |file: &str, pem: String| {
        let path = dir.join(file);
        std::fs::write(&path, pem).unwrap();
        path.to_str().unwrap().to_string()
    };
    let config = HubConfig {
        listen: "127.0.0.1:0".into(),
        cert: write("hub.pem", leaf.chain_pem()),
        key: write("hub.key", leaf.key().pem()),
        ca_cert: write("ca.pem", ca.pem()),
        vmac: [0x02, 0, 0, 0, 0, 0x01],
        device_uuid: [0x5a; 16],
        admission_limits: ScHubAdmissionLimits::default(),
        graceful_timeouts: ScHubGracefulTimeouts::default(),
        handshake_timeouts: ScHubHandshakeTimeouts::default(),
        admission_policy: AdmissionPolicy::AllowAll,
        probe_policy: ScHubProbePolicy::default(),
        broadcast_rate: ScHubBroadcastRatePolicy::default(),
        control_rate: ScControlRateLimit::default(),
        relay_send_budget: Duration::from_secs(5),
        certificate_bindings: None,
        tls: crate::tls::ScTlsSettings::default(),
    };
    let hub = PyScHub {
        inner: Arc::new(Mutex::new(None)),
        lent: Arc::default(),
        config,
        address: Arc::new(Mutex::new(None)),
    };
    Fixture { hub, dir }
}

async fn start(hub: &PyScHub) {
    let started = PyScHub::begin(&hub.inner, &hub.lent, &hub.address, &hub.config).await;
    assert!(started.is_ok(), "the hub starts");
}

async fn stop(hub: &PyScHub) {
    PyScHub::end(&hub.inner, &hub.lent).await;
}

/// `status()` and `sessions()` hold the hub across an await; a lend made
/// meanwhile still gets the running hub's view.
#[tokio::test]
async fn a_lend_does_not_wait_for_a_call_that_holds_the_hub() {
    let fixture = fixture("held");
    let hub = &fixture.hub;
    start(hub).await;
    let held = hub.inner.lock().await;
    let Ok(view) = hub.port_status() else {
        panic!("a lend was refused while a call held the hub");
    };
    assert!(view.enabled());
    drop(held);
    stop(hub).await;
}

/// A stopped hub is not lent (BacnetStateError, "not_running"); started
/// again, it lends the new run's view, while the old one reads as stopped.
#[tokio::test]
async fn a_stopped_hub_is_not_lent_and_a_restarted_one_lends_its_new_view() {
    Python::initialize();
    let fixture = fixture("restart");
    let hub = &fixture.hub;
    assert!(hub.port_status().is_err(), "not started yet");
    start(hub).await;
    let Ok(first) = hub.port_status() else {
        panic!("the running hub is lent");
    };
    stop(hub).await;
    assert!(!first.enabled(), "the first run's view reads as stopped");
    let Err(refused) = hub.port_status() else {
        panic!("a stopped hub was lent");
    };
    Python::attach(|py| {
        let state = refused.value(py).getattr("state").unwrap();
        assert_eq!(state.extract::<String>().unwrap(), "not_running");
    });
    start(hub).await;
    let Ok(second) = hub.port_status() else {
        panic!("the restarted hub is lent");
    };
    assert!(second.enabled());
    assert!(!first.enabled());
    assert!(!Arc::ptr_eq(&first, &second), "a new run lends a new view");
    stop(hub).await;
}
