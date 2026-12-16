//! The SC server builder over real TLS on loopback (#2852, design note
//! §6.6 and §6.17): what port 2's storage holds is in force before the
//! builder's first dial (Decision (lead, 2026-12-13)), so a hub the built
//! trust would take and the stored trust would not never completes a
//! handshake; a stored set the link refuses refuses the build before any
//! connection, as do storage that can't be read and a set stored for a
//! port that shares the link; and a stored set that passes runs from the
//! first dial, the start finding it in force.
use super::*;
use crate::server::warn_spy::WarnSpy;
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::NetworkPortEntry;
use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::ScNodeTlsConfig;
use std::net::SocketAddr;
use tokio::net::TcpListener;
use tokio_rustls::rustls;

const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];

/// Two CAs, and the node's leaf from the first.
struct Site {
    first: Ca,
    second: Ca,
    node: Leaf,
}

impl Site {
    fn new() -> Self {
        let first = Ca::new();
        let node = first.leaf(Spec::names(["node"]));
        Self {
            first,
            second: Ca::new(),
            node,
        }
    }

    /// The configuration the builder is given: both CAs trusted.
    fn built(&self) -> ScNodeTlsConfig {
        let cas = vec![self.first.der(), self.second.der()];
        ScNodeTlsConfig::from_der(cas, vec![self.node.der()], self.node.key().der()).unwrap()
    }

    /// What storage holds: the node's key certified by the second CA,
    /// with `issuers` the issuer Files.
    fn stored(&self, issuers: [&Ca; 2]) -> ScPortSnapshot {
        let operational = self.second.certify(self.node.key(), Spec::names(["node"]));
        let [first, second] = issuers.map(|ca| ca.pem().into_bytes());
        ScPortSnapshot::new(
            ScPortOrigin::Changed,
            operational.pem().into_bytes(),
            [first, second],
            ScPortOrigin::Configured,
            false,
            false,
        )
    }

    /// Port 2's builder, over `store`, toward `hub`.
    fn builder(&self, hub: SocketAddr, store: &Arc<Store>) -> sc_builder::ScServerBuilder {
        self.builder_of(&[2], hub, store)
    }

    /// The builder of a device with the BACnet/SC ports `instances`, all
    /// on the one link.
    fn builder_of(
        &self,
        instances: &[u32],
        hub: SocketAddr,
        store: &Arc<Store>,
    ) -> sc_builder::ScServerBuilder {
        let mut identity = DeviceIdentity::new(2852, 0)
            .unwrap()
            .with_device_uuid(sc_builder::TEST_DEVICE_UUID);
        for &instance in instances {
            let entry = NetworkPortEntry::sc(instance, 10 * instance, VMAC);
            identity = identity.with_network_port(entry).unwrap();
        }
        BACnetServer::sc_builder()
            .device(identity)
            .hub_url(&format!("wss://127.0.0.1:{}", hub.port()))
            .tls_config(self.built())
            .vmac(VMAC)
            .device_uuid(sc_builder::TEST_DEVICE_UUID)
            .sc_port_persistence(store.clone())
    }
}

/// Port 2.
fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
}

/// A TLS server on `ca`'s leaf for 127.0.0.1, counting the TCP connections
/// it takes and the handshakes that complete; each is dropped after.
async fn counting_hub(ca: &Ca) -> (SocketAddr, Arc<[AtomicUsize; 2]>) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let leaf = ca.leaf(Spec::names(["127.0.0.1"]));
    let config = rustls::ServerConfig::builder_with_protocol_versions(&[&rustls::version::TLS13])
        .with_no_client_auth()
        .with_single_cert(leaf.chain(), leaf.key().der())
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let counts = Arc::new([AtomicUsize::new(0), AtomicUsize::new(0)]);
    let counting = Arc::clone(&counts);
    tokio::spawn(async move {
        while let Ok((tcp, _)) = listener.accept().await {
            counting[0].fetch_add(1, Ordering::SeqCst);
            if acceptor.accept(tcp).await.is_ok() {
                counting[1].fetch_add(1, Ordering::SeqCst);
            }
        }
    });
    (addr, counts)
}

/// The gate on the builder's hub dial: storage drops the first CA, which
/// issued the hub's certificate and which the builder was given. No
/// handshake with the hub completes. With nothing stored, the same
/// builder's handshake does.
#[tokio::test]
async fn a_stored_set_is_in_force_before_the_builder_s_first_dial() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;

    let empty = Arc::new(Store::default());
    assert!(bounded(site.builder(hub, &empty).build()).await.is_err());
    wait_until("the built trust's handshake", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;

    let store = Arc::new(Store::default());
    store.put(port(), site.stored([&site.second, &site.second]));
    let Err(error) = bounded(site.builder(hub, &store).build()).await else {
        panic!("the hub's certificate is refused under the stored trust");
    };
    let error = Error::from(error);
    assert!(!error.to_string().contains("BACnet/SC port 2"), "{error}");
    wait_until("the stored trust's attempt", async || {
        counts[0].load(Ordering::SeqCst) == 2
    })
    .await;
    assert_eq!(counts[1].load(Ordering::SeqCst), 1);
}

/// A stored set the link refuses (an operational certificate for another
/// key) refuses the build, naming the port, before any connection.
#[tokio::test]
async fn a_stored_set_the_link_refuses_refuses_the_build_before_any_connection() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    let store = Arc::new(Store::default());
    let stranger = site.second.leaf(Spec::names(["node"]));
    let refused = ScPortSnapshot::new(
        ScPortOrigin::Changed,
        stranger.pem().into_bytes(),
        [site.second.pem().into_bytes(), Vec::new()],
        ScPortOrigin::Configured,
        false,
        false,
    );
    store.put(port(), refused);
    let Err(error) = bounded(site.builder(hub, &store).build()).await else {
        panic!("a stored set the link refuses refuses the build");
    };
    let error = Error::from(error);
    let text = error.to_string();
    assert!(
        text.contains("BACnet/SC port 2: the stored values were refused"),
        "{text}"
    );
    assert!(text.contains("UNKNOWN_CERTIFICATE_KEY"), "{text}");
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);
}

/// A stored set that passes runs from the builder's first dial: the hub,
/// issued by the first CA, admits the node only on the stored operational
/// certificate (a certificate binding names its SHA-256), so the one it
/// was given is refused; the start finds the set in force and changes
/// nothing, and the difference from what the builder was given is logged
/// once.
#[tokio::test]
async fn a_stored_set_that_passes_runs_from_the_first_dial() {
    use bacnet_transport::sc_hub::{ScHubCertificateBinding, ScHubCertificateBindings};
    let (spy, _guard) = WarnSpy::install();
    let site = Site::new();
    let stored = site.stored([&site.second, &site.first]);
    let digest = bacnet_transport::sc_tls::certificate_sha256(&stored.operational_certificate);
    let binding = ScHubCertificateBinding::new(
        sc_builder::TEST_DEVICE_UUID,
        vec![VMAC],
        vec![digest.unwrap()],
    );
    let bindings = ScHubCertificateBindings::new(vec![binding.unwrap()]).unwrap();
    let leaf = site.first.leaf(Spec::names(["127.0.0.1"]));
    let cas = vec![site.first.der(), site.second.der()];
    let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
    let tls = tls.with_certificate_bindings(bindings);
    let hub = bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
        .await
        .unwrap();
    let hub_addr = hub.local_addr().unwrap();

    let empty = Arc::new(Store::default());
    assert!(
        bounded(site.builder(hub_addr, &empty).build())
            .await
            .is_err()
    );
    assert_eq!(bounded(hub.status()).await.admin_denied, 1);

    let store = Arc::new(Store::default());
    store.put(port(), stored);
    let mut server = bounded(site.builder(hub_addr, &store).build())
        .await
        .unwrap();
    let status = bounded(hub.status()).await;
    assert_eq!((status.admin_denied, status.client_count), (1, 1));
    let differ = spy
        .warnings()
        .into_iter()
        .filter(|warning| warning.message.contains("an activation stored differ"))
        .count();
    assert_eq!(differ, 1);
    server.stop().await.unwrap();
}

/// Storage that can't be read refuses the build before any connection,
/// as does a set stored for a port that shares the link with another
/// (the builder refuses any set once the link has more than one port),
/// and a direct-connect setting stored on: the builder's link has no
/// direct function.
#[tokio::test]
async fn unreadable_storage_and_a_shared_link_refuse_the_build_before_any_connection() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    let unreadable = Arc::new(Store::default());
    unreadable.fail_loads("the disk is gone");
    let shared = Arc::new(Store::default());
    shared.put(port(), site.stored([&site.second, &site.first]));
    let accepting = Arc::new(Store::default());
    let mut on = site.stored([&site.second, &site.first]);
    (on.settings_origin, on.direct_accept) = (ScPortOrigin::Changed, true);
    accepting.put(port(), on);
    for (builder, why) in [
        (
            site.builder(hub, &unreadable),
            "its storage could not be read",
        ),
        (site.builder_of(&[2, 3], hub, &shared), "it shares its link"),
        (
            site.builder(hub, &accepting),
            "the stored values were refused: PROPERTY / INVALID_CONFIGURATION_DATA for \
             SC_DIRECT_CONNECT_ACCEPT_ENABLE: \"stored on, but the link was not built to accept",
        ),
    ] {
        let Err(error) = bounded(builder.build()).await else {
            panic!("refused: {why}");
        };
        let text = Error::from(error).to_string();
        assert!(text.contains(&format!("BACnet/SC port 2: {why}")), "{text}");
    }
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);
}

#[path = "sc_port_claim_live_tests.rs"]
mod claim;
