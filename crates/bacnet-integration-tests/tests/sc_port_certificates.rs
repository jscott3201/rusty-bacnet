//! The high-level client's BACnet/SC certificate steps against a device at
//! protocol revision 24, over real TLS on loopback (#2852): staged,
//! validated and activated by a peer the device's policy allows, after
//! which the device dials under the new trust; and each step refused, with
//! nothing changed, by a device that keeps the default policy. Only with
//! `sc-tls`.
#![cfg(feature = "sc-tls")]
#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bacnet_client::client::BACnetClient;
use bacnet_objects::DeviceIdentity;
use bacnet_objects::device_identity::NetworkPortEntry;
use bacnet_objects::network_port::{
    ScPortChangeKind, ScPortPersistence, ScPortSaveError, ScPortSnapshot,
};
use bacnet_ops::limits::RequestLimits;
use bacnet_ops::sc_port::{CertificateSlot, ScPortFault, check_certificate};
use bacnet_ops::{Client, Device, DeviceAddress, OpsError};
use bacnet_server::policy::FnPolicy;
use bacnet_server::server::BACnetServer;
use bacnet_services::file::FileAccessMethod;
use bacnet_test_pki::{Ca, Leaf, Spec};
use bacnet_test_support::{bounded, wait_until};
use bacnet_transport::sc::{ScReconnectConfig, ScTransport};
use bacnet_transport::sc_hub::{ScHub, ScHubTlsConfig};
use bacnet_transport::sc_tls::{ScNodeTlsConfig, ScPortTls, TlsWebSocket};
use bacnet_types::enums::ObjectType;
use bacnet_types::error::Error;
use bacnet_types::primitives::ObjectIdentifier;
use bacnet_types::protocol_revision::ProtocolRevision;
use tokio::net::TcpListener;

type Server = BACnetServer<ScTransport<TlsWebSocket>>;
type Peer = Client<ScTransport<TlsWebSocket>>;

const PASSWORD: &str = "open sesame";
const VMAC: [u8; 6] = [0x02, 0, 0, 0, 0, 0x01];
const PEER: [u8; 6] = [0x02, 0, 0, 0, 0, 0x99];
const UUID: [u8; 16] = [0x28; 16];

/// What a port's storage holds, in memory.
#[derive(Default)]
struct Store(Mutex<HashMap<ObjectIdentifier, ScPortSnapshot>>);

impl ScPortPersistence for Store {
    fn load(&self, port: ObjectIdentifier) -> Result<Option<ScPortSnapshot>, Error> {
        Ok(self.0.lock().unwrap().get(&port).cloned())
    }

    fn save(
        &self,
        port: ObjectIdentifier,
        snapshot: &ScPortSnapshot,
    ) -> Result<(), ScPortSaveError> {
        self.0.lock().unwrap().insert(port, snapshot.clone());
        Ok(())
    }
}

/// Two CAs, and the device's certificate from the first.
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

    /// A hub whose certificate `by` issued, taking the clients `trusted`
    /// issued.
    async fn hub(&self, by: &Ca, trusted: &[&Ca]) -> ScHub {
        let leaf = by.leaf(Spec::names(["127.0.0.1"]));
        let cas = trusted.iter().map(|ca| ca.der()).collect();
        let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        bounded(ScHub::start("127.0.0.1:0", tls, [0x10; 6], [0x10; 16]))
            .await
            .unwrap()
    }

    /// The device at revision 24 on the hub at `at`, given the first CA's
    /// certificate and trusting that CA alone, with port 2 on BACnet/SC.
    async fn device(&self, at: SocketAddr, store: &Arc<Store>, policy: Option<FnPolicy>) -> Server {
        let identity = DeviceIdentity::new(2852, 0)
            .unwrap()
            .with_device_uuid(UUID)
            .with_protocol_revision(ProtocolRevision::R24)
            .with_network_port(NetworkPortEntry::sc(2, 20, VMAC))
            .unwrap();
        let given = ScNodeTlsConfig::from_der(
            vec![self.first.der()],
            vec![self.node.der()],
            self.node.key().der(),
        );
        let mut builder = BACnetServer::sc_builder()
            .device(identity)
            .hub_url(&format!("wss://127.0.0.1:{}", at.port()))
            .tls_config(given.unwrap())
            .vmac(VMAC)
            .device_uuid(UUID)
            .sc_port_persistence(store.clone())
            .reconnect(ScReconnectConfig {
                initial_delay_ms: 1_000,
                max_delay_ms: 1_000,
                max_retries: Some(60),
            })
            .reinit_password(PASSWORD)
            .on_reinitialize(|_, _| Ok(()));
        if let Some(policy) = policy {
            builder = builder.policy(policy);
        }
        bounded(builder.build()).await.unwrap()
    }

    /// A peer of the second CA on the hub at `at`, which trusts both, and
    /// its handle on the device.
    async fn peer(&self, at: SocketAddr) -> (Peer, Device<ScTransport<TlsWebSocket>>) {
        let leaf = self.second.leaf(Spec::names(["peer"]));
        let cas = vec![self.first.der(), self.second.der()];
        let tls = ScNodeTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        let url = format!("wss://127.0.0.1:{}", at.port());
        let transport = bounded(ScPortTls::new(tls).connect(&url, PEER))
            .await
            .unwrap()
            .with_device_uuid([0x99; 16]);
        let low = BACnetClient::generic_builder().transport(transport);
        let low = Arc::new(bounded(low.build()).await.unwrap());
        let peer = Client::new(low, Arc::new(RequestLimits::new(1_000)));
        let device = peer.device(DeviceAddress::new(0, &VMAC).unwrap()).await;
        (peer, device.unwrap())
    }
}

fn port() -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::NETWORK_PORT, 2).unwrap()
}

/// What `file` holds, read by `peer`.
async fn holds(peer: &Peer, file: ObjectIdentifier) -> Vec<u8> {
    let access = FileAccessMethod::Stream {
        file_start_position: 0,
        requested_octet_count: 4096,
    };
    let low = peer.low_level();
    let ack = bounded(low.atomic_read_file_decoded(&VMAC, file, access)).await;
    match ack.unwrap().access {
        bacnet_services::file::FileReadAckMethod::Stream { file_data, .. } => file_data,
        other => panic!("a stream was asked for: {other:?}"),
    }
}

/// An address that stays while the hub behind it changes.
async fn relay(target: SocketAddr) -> (SocketAddr, Arc<Mutex<SocketAddr>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let target = Arc::new(Mutex::new(target));
    let towards = Arc::clone(&target);
    tokio::spawn(async move {
        while let Ok((mut near, _)) = listener.accept().await {
            let hub = *towards.lock().unwrap();
            tokio::spawn(async move {
                if let Ok(mut far) = tokio::net::TcpStream::connect(hub).await {
                    let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                }
            });
        }
    });
    (addr, target)
}

/// Where the device's connection to `hub` comes from, while it has one.
async fn connected_from(hub: &ScHub) -> Option<SocketAddr> {
    let sessions = bounded(hub.sessions()).await;
    let device = sessions.into_iter().find(|session| session.vmac == VMAC);
    device.map(|session| session.peer_address)
}

/// The whole flow through the high-level client. The device trusts the
/// first CA alone. The peer finds the port's Files by reading the port,
/// stages a certificate of the second CA for the device's key and that CA
/// in the free issuer slot, reads the device's verdict, and activates: the
/// device connects again. The hub then gives way, behind the address the
/// device dials, to one only the second CA's clients may join, with a
/// certificate of that CA: the device joins it.
#[tokio::test]
async fn a_peer_stages_validates_and_activates_a_new_ca() {
    let site = Site::new();
    let mut hub = site.hub(&site.first, &[&site.first, &site.second]).await;
    let (at, behind) = relay(hub.local_addr().unwrap()).await;
    let store = Arc::new(Store::default());
    let permit = FnPolicy::new().sc_port_change(|context| context.port == 2);
    let mut server = site.device(at, &store, Some(permit)).await;
    let (peer, device) = site.peer(at).await;

    let files = bounded(device.sc_port(port())).await.unwrap();
    assert_eq!(files.port, port());
    assert_eq!(files.changes_pending, Some(false));
    let operational = files.file(CertificateSlot::Operational);
    assert_eq!(
        holds(&peer, operational).await,
        site.node.pem().into_bytes()
    );

    let renewed = site
        .second
        .certify(site.node.key(), Spec::names(["renewed"]));
    let slots = [
        (CertificateSlot::Operational, renewed.pem()),
        (CertificateSlot::SecondIssuer, site.second.pem()),
    ];
    for (slot, pem) in &slots {
        let staged = bounded(device.stage_sc_certificate(&files, *slot, pem.as_bytes())).await;
        let staged = staged.unwrap();
        assert_eq!((staged.slot, staged.file), (*slot, files.file(*slot)));
        assert_eq!(holds(&peer, staged.file).await, pem.as_bytes());
    }
    let pending = bounded(device.sc_port(port())).await.unwrap();
    assert_eq!(pending.changes_pending, Some(true));

    let validation = bounded(device.validate_sc_port(port())).await.unwrap();
    assert!(validation.verdict.passed(), "{}", validation.verdict);
    let before = connected_from(&hub).await.unwrap();
    bounded(device.activate_changes(Some(PASSWORD)))
        .await
        .unwrap();
    wait_until("the device connects again", async || {
        connected_from(&hub).await.is_some_and(|now| now != before)
    })
    .await;
    let stored = store.load(port()).unwrap().unwrap();
    assert_eq!(stored.operational_certificate, renewed.pem().into_bytes());

    // Only the second CA now: the device's new certificate is its.
    bounded(peer.low_level().stop()).await.unwrap();
    let second = site.hub(&site.second, &[&site.second]).await;
    *behind.lock().unwrap() = second.local_addr().unwrap();
    bounded(hub.stop()).await;
    wait_until("the device is on the second CA's hub", async || {
        connected_from(&second).await.is_some()
    })
    .await;
    bounded(server.stop()).await.unwrap();
}

/// A device that keeps the default policy refuses each write, and nothing
/// changes: the Files hold what they did and nothing waits. The activation
/// then has nothing to put in force, so the device takes it without asking
/// its policy and stays connected as it was.
#[tokio::test]
async fn without_a_policy_each_step_is_refused() {
    let site = Site::new();
    let hub = site.hub(&site.first, &[&site.first, &site.second]).await;
    let at = hub.local_addr().unwrap();
    let store = Arc::new(Store::default());
    let mut server = site.device(at, &store, None).await;
    let (peer, device) = site.peer(at).await;

    let files = bounded(device.sc_port(port())).await.unwrap();
    let renewed = site
        .second
        .certify(site.node.key(), Spec::names(["renewed"]));
    let operational = files.file(CertificateSlot::Operational);
    let refused = |error: OpsError| {
        assert!(matches!(error, OpsError::Refused { .. }), "{error:?}");
    };
    let renewed = renewed.pem();
    let staged =
        device.stage_sc_certificate(&files, CertificateSlot::Operational, renewed.as_bytes());
    refused(bounded(staged).await.unwrap_err());
    refused(bounded(device.validate_sc_port(port())).await.unwrap_err());
    let before = connected_from(&hub).await.unwrap();
    bounded(device.activate_changes(Some(PASSWORD)))
        .await
        .unwrap();
    assert_eq!(connected_from(&hub).await, Some(before));

    assert_eq!(
        holds(&peer, operational).await,
        site.node.pem().into_bytes()
    );
    let after = bounded(device.sc_port(port())).await.unwrap();
    assert_eq!(after.changes_pending, Some(false));
    assert_eq!(after.certificates, files.certificates);
    bounded(server.stop()).await.unwrap();
}

/// A device that takes File_Size 0 and then refuses the certificate's
/// write leaves the File empty, and the error says so, with the device's
/// refusal under it.
#[tokio::test]
async fn a_file_emptied_and_then_refused_is_reported_empty() {
    let site = Site::new();
    let hub = site.hub(&site.first, &[&site.first, &site.second]).await;
    let at = hub.local_addr().unwrap();
    let store = Arc::new(Store::default());
    let asked = Arc::new(AtomicUsize::new(0));
    let once = Arc::clone(&asked);
    let policy = FnPolicy::new().sc_port_change(move |context| {
        context.kind == ScPortChangeKind::OperationalCertificate
            && once.fetch_add(1, Ordering::SeqCst) == 0
    });
    let mut server = site.device(at, &store, Some(policy)).await;
    let (peer, device) = site.peer(at).await;

    let files = bounded(device.sc_port(port())).await.unwrap();
    let renewed = (site
        .second
        .certify(site.node.key(), Spec::names(["renewed"])))
    .pem();
    let slot = CertificateSlot::Operational;
    let error = bounded(device.stage_sc_certificate(&files, slot, renewed.as_bytes())).await;
    let error = error.unwrap_err();
    let OpsError::ScPort(ScPortFault::Emptied { file, .. }) = &error else {
        panic!("{error:?}");
    };
    assert_eq!(*file, files.file(slot));
    assert!(error.remote().is_some(), "{error:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert_eq!(holds(&peer, *file).await, b"");
    bounded(server.stop()).await.unwrap();
}

/// What isn't a certificate for its slot is refused before anything is
/// sent: a key, two certificates, a CA's in the operational slot and a
/// device's in an issuer slot.
#[test]
fn input_that_is_not_the_slot_s_certificate_is_refused() {
    let site = Site::new();
    let node = site.node.pem();
    let ca = site.first.pem();
    let not = |slot, pem: &str| {
        let refused = check_certificate(slot, pem.as_bytes()).unwrap_err();
        assert!(
            matches!(refused, ScPortFault::NotACertificate { .. }),
            "{refused:?}"
        );
    };
    not(CertificateSlot::Operational, &site.node.key().pem());
    not(CertificateSlot::Operational, &format!("{node}{ca}"));
    not(CertificateSlot::Operational, &ca);
    not(CertificateSlot::FirstIssuer, &node);
    not(CertificateSlot::SecondIssuer, "");
    let fingerprint = check_certificate(CertificateSlot::Operational, node.as_bytes()).unwrap();
    assert_eq!(
        Some(fingerprint),
        bacnet_transport::sc_tls::certificate_sha256(node.as_bytes())
    );
    assert!(check_certificate(CertificateSlot::FirstIssuer, ca.as_bytes()).is_ok());
}
