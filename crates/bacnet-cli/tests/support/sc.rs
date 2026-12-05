use super::{Files, bounded, command};
use bacnet_objects::database::ObjectDatabase;
use bacnet_objects::device::{DeviceConfig, DeviceObject};
use bacnet_server::server::BACnetServer;
use bacnet_test_pki::{Ca, Spec, Usage};
use bacnet_transport::{
    sc::ScTransport,
    sc_hub::{ScHub, ScHubHandshakeTimeouts, ScHubTlsConfig},
    sc_tls::{ScNodeTlsConfig, TlsWebSocket},
};
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio_rustls::TlsAcceptor;

pub use bacnet_test_pki::Leaf;

static IDENTITY: AtomicU64 = AtomicU64::new(32);

/// A site CA with a name of its own, so a leaf of another site is refused
/// as of an unknown issuer.
pub struct Site {
    pub ca: Ca,
}

impl Site {
    pub fn new() -> Self {
        let name = format!(
            "ephemeral site {}",
            IDENTITY.fetch_add(1, Ordering::Relaxed)
        );
        Self {
            ca: Ca::root(Spec::new().common_name(name)),
        }
    }

    /// A leaf for `name` with `usage` alone, valid from January 1 of the
    /// first year of `dates` to January 1 of the second when given.
    pub fn leaf(&self, name: &str, usage: Usage, dates: Option<(i32, i32)>) -> Leaf {
        let mut spec = Spec::names([name]).usage(usage);
        if let Some((start, end)) = dates {
            spec = spec.valid((start, 1, 1), (end, 1, 1));
        }
        self.ca.leaf(spec)
    }

    pub fn roots(&self) -> rustls::RootCertStore {
        let mut roots = rustls::RootCertStore::empty();
        roots.add(self.ca.der()).unwrap();
        roots
    }

    pub fn client(&self, leaf: &Leaf) -> ScNodeTlsConfig {
        ScNodeTlsConfig::from_der(vec![self.ca.der()], leaf.chain(), leaf.key().der()).unwrap()
    }

    pub fn hub_tls_config(&self) -> ScHubTlsConfig {
        let hub = self.leaf("127.0.0.1", Usage::ServerAuth, None);
        ScHubTlsConfig::from_der(vec![self.ca.der()], hub.chain(), hub.key().der()).unwrap()
    }

    // Independent raw TLS peer, including the TLS 1.2 negative oracle.
    pub fn acceptor(&self, version: &'static rustls::SupportedProtocolVersion) -> TlsAcceptor {
        let hub = self.leaf("127.0.0.1", Usage::ServerAuth, None);
        let verifier = rustls::server::WebPkiClientVerifier::builder(Arc::new(self.roots()))
            .build()
            .unwrap();
        let config = rustls::ServerConfig::builder_with_protocol_versions(&[version])
            .with_client_cert_verifier(verifier)
            .with_single_cert(hub.chain(), hub.key().der())
            .unwrap();
        TlsAcceptor::from(Arc::new(config))
    }
}

pub fn cli(files: &Files, url: &str, leaf: &Leaf) -> Command {
    let mut cmd = command();
    let identity = IDENTITY.fetch_add(1, Ordering::Relaxed);
    cmd.args([
        "--sc",
        "--json",
        "--timeout",
        "1000",
        "--sc-url",
        url,
        "--sc-cert",
    ])
    .arg(files.write("operational é.pem", leaf.pem()))
    .arg("--sc-key")
    .arg(files.write("operational é.key", leaf.key().pem()))
    .arg("--sc-vmac")
    .arg(format!("02{identity:010x}"))
    .arg("--sc-device-uuid")
    .arg(format!("{identity:032x}"));
    cmd
}

pub fn read(cmd: &mut Command) -> &mut Command {
    // The IP:port spelling of six MAC octets: on SC these are the fixture
    // server's VMAC, NOT an IP destination to dial. The hex VMAC spelling
    // (02:00:00:00:00:01) is tested in sc_handshake.rs.
    cmd.args(["read", "2.0.0.0:1", "dev:123", "object-name"])
}

#[derive(Default)]
pub struct Fixture {
    pub hub: Option<ScHub>,
    pub server: Option<BACnetServer<ScTransport<TlsWebSocket>>>,
    pub url: String,
    /// Site credentials for the post-stop probe of the hub.
    probe: Option<ScNodeTlsConfig>,
}

impl Fixture {
    pub async fn start(&mut self, site: &Site) {
        self.hub = Some(
            bounded(ScHub::start_with_tls_config(
                "127.0.0.1:0",
                site.hub_tls_config(),
                [2, 0, 0, 0, 0, 9],
                [9; 16],
                ScHubHandshakeTimeouts::default(),
            ))
            .await
            .unwrap(),
        );
        self.url = format!("wss://{}", self.hub.as_ref().unwrap().local_addr().unwrap());
        let leaf = site.leaf("server", Usage::ClientAuth, None);
        let tls = site.client(&leaf);
        self.probe = Some(tls.clone());
        let ws = bounded(TlsWebSocket::connect(&self.url, tls))
            .await
            .unwrap();
        let transport = ScTransport::new(ws, [2, 0, 0, 0, 0, 1]).with_device_uuid([1; 16]);
        let mut db = ObjectDatabase::new();
        db.add(Box::new(
            DeviceObject::new(DeviceConfig {
                identity: bacnet_objects::DeviceIdentity::new(123, 0)
                    .expect("valid Device identity")
                    .with_name("CLI site device"),
                ..Default::default()
            })
            .unwrap(),
        ))
        .unwrap();
        // Build awaits SC ConnectAccept; subsequent CLI ReadProperty is the
        // application readiness barrier. Distinct hub/server/CLI VMACs AND UUIDs.
        self.server = Some(
            bounded(Box::pin(
                BACnetServer::generic_builder()
                    .device(bacnet_objects::DeviceIdentity::new(123, 0).unwrap())
                    .transport(transport)
                    .database(db)
                    .build(),
            ))
            .await
            .unwrap(),
        );
    }

    async fn stop(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        if let Some(server) = &mut self.server {
            let result = tokio::time::timeout(Duration::from_secs(5), server.stop()).await;
            if !matches!(result, Ok(Ok(()))) {
                errors.push(format!("server stop: {result:?}"));
            }
        }
        // Server stop joins its producers/requests; dropping it also releases
        // its private NetworkLayer/transport before shutting down the hub.
        self.server = None;
        if let Some(hub) = &mut self.hub {
            if let Err(error) = tokio::time::timeout(Duration::from_secs(5), hub.stop()).await {
                errors.push(format!("hub stop: {error}"));
            }
            // The hub's port is ephemeral, and a parallel test process can
            // bind it once it is free, so a refused connect can't show the
            // listener closed (#1398). The accept task owns the listener, and
            // status reports whether that task has finished. Only this hub
            // can finish TLS with the site's credentials, so a completed dial
            // means it still answers, whatever else holds the port now.
            if hub.status().await.listening {
                errors.push("hub accept task outlived stop".into());
            }
            if let Some(tls) = self.probe.take() {
                let dial = tokio::time::timeout(
                    Duration::from_secs(5),
                    TlsWebSocket::connect(&self.url, tls),
                )
                .await;
                if matches!(dial, Ok(Ok(_))) {
                    errors.push("stopped hub completed a TLS and WebSocket handshake".into());
                }
            }
        }
        errors
    }
}

pub async fn with_fixture(test: impl AsyncFnOnce(&mut Fixture)) {
    let mut fixture = Fixture::default();
    // `#[tokio::test]` polls on the test thread's 2 MiB stack, and unboxed,
    // these debug-build futures took about 2 MB of it on macOS and overflowed
    // it on Windows (#950). Boxed, a test needs about 0.6 MB.
    let result = AssertUnwindSafe(Box::pin(bounded(test(&mut fixture))))
        .catch_unwind()
        .await;
    let errors = fixture.stop().await;
    assert!(
        errors.is_empty(),
        "joined endpoint cleanup failed: {errors:?}"
    );
    if let Err(panic) = result {
        std::panic::resume_unwind(panic);
    }
}
