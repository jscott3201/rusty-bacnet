//! A BACnet/SC device at protocol revision 24 over real TLS on loopback
//! (#2852, design note §4.3 and §6.5 to §6.8), through the SC server
//! builder: a peer moves the device to another CA with the services any
//! client has, and the device dials under it, then and after a restart;
//! without a policy the same peer changes nothing; and each piece the
//! claim needs refuses the build alone, before any connection.
use super::*;
use crate::policy::FnPolicy;
use bacnet_client::client::BACnetClient;
use bacnet_encoding::constructed::sc_port::decode_health;
use bacnet_objects::network_port::ScPortProfile;
use bacnet_services::file::{FileAccessMethod, FileReadAckMethod, FileWriteAccessMethod};
use bacnet_transport::sc::{ScReconnectConfig, ScTransport};
use bacnet_transport::sc_tls::{ScPortTls, TlsWebSocket};
use bacnet_types::enums::{NetworkPortCommand, ReinitializedState};
use bacnet_types::error::RemoteError;
use bacnet_types::protocol_revision::ProtocolRevision;
use rustls::pki_types::CertificateSigningRequestDer;
use rustls::pki_types::pem::PemObject;

type Server = BACnetServer<ScTransport<TlsWebSocket>>;
type Client = BACnetClient<ScTransport<TlsWebSocket>>;

const PASSWORD: &str = "open sesame";
const HUB: [u8; 6] = [0x10; 6];
const PEER: [u8; 6] = [0x02, 0, 0, 0, 0, 0x99];
/// The certificate Files of port 2, in the order of their slots: the
/// operational certificate, two issuers, the signing request.
const FILES: [u32; 4] = {
    let files = bacnet_objects::network_port::ScCertificateFiles::DEFAULT;
    let [first, second] = files.issuers;
    [files.operational, first, second, files.signing_request]
};

fn file(slot: usize) -> ObjectIdentifier {
    ObjectIdentifier::new(ObjectType::FILE, FILES[slot]).unwrap()
}

/// What the device redials on once a connection is lost: after a second,
/// the shortest wait revision 24 has a value for.
fn reconnect() -> ScReconnectConfig {
    ScReconnectConfig {
        initial_delay_ms: 1_000,
        max_delay_ms: 1_000,
        max_retries: Some(60),
    }
}

impl super::Site {
    /// Port 2's builder at revision 24 with every piece the claim needs.
    fn claiming(&self, hub: SocketAddr, store: &Arc<Store>) -> sc_builder::ScServerBuilder {
        let mut builder = self.builder(hub, store);
        let claimed = std::mem::take(&mut builder.config.device);
        builder
            .device(claimed.with_protocol_revision(ProtocolRevision::R24))
            .reconnect(reconnect())
            .reinit_password(PASSWORD)
            .on_reinitialize(|_, _| Ok(()))
    }

    /// A hub whose certificate `by` issued and which takes the clients
    /// `trusted` issued.
    async fn hub(&self, by: &Ca, trusted: &[&Ca]) -> ScHub {
        let leaf = by.leaf(Spec::names(["127.0.0.1"]));
        let cas = trusted.iter().map(|ca| ca.der()).collect();
        let tls = ScHubTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        bounded(ScHub::start("127.0.0.1:0", tls, HUB, [0x10; 16]))
            .await
            .unwrap()
    }

    /// A peer of the second CA on `hub`, which trusts both.
    async fn peer(&self, hub: SocketAddr) -> Client {
        let leaf = self.second.leaf(Spec::names(["peer"]));
        let cas = vec![self.first.der(), self.second.der()];
        let tls = ScNodeTlsConfig::from_der(cas, leaf.chain(), leaf.key().der()).unwrap();
        let url = format!("wss://127.0.0.1:{}", hub.port());
        let transport = bounded(ScPortTls::new(tls).connect(&url, PEER))
            .await
            .unwrap()
            .with_device_uuid([0x99; 16]);
        let builder = BACnetClient::generic_builder().transport(transport);
        bounded(builder.build()).await.unwrap()
    }
}

/// Replace the File in `slot` with `pem`, as a peer does: its File_Size
/// to zero, then the octets from the start.
async fn replace(peer: &Client, slot: usize, pem: &str) -> Result<(), Error> {
    let size = PropertyIdentifier::FILE_SIZE;
    let zero = vec![0x21, 0];
    let cut = peer.write_property(&VMAC, file(slot), size, None, zero, None);
    bounded(cut).await?;
    put(peer, slot, pem).await
}

/// Write `pem` from the start of the File in `slot`.
async fn put(peer: &Client, slot: usize, pem: &str) -> Result<(), Error> {
    let access = FileWriteAccessMethod::Stream {
        file_start_position: 0,
        file_data: pem.as_bytes().to_vec(),
    };
    bounded(peer.atomic_write_file(&VMAC, file(slot), access))
        .await
        .map(drop)
}

/// What the File in `slot` holds, read by the peer.
async fn holds(peer: &Client, slot: usize) -> Vec<u8> {
    let access = FileAccessMethod::Stream {
        file_start_position: 0,
        requested_octet_count: 4096,
    };
    let ack = bounded(peer.atomic_read_file_decoded(&VMAC, file(slot), access))
        .await
        .unwrap();
    assert!(ack.end_of_file);
    let FileReadAckMethod::Stream { file_data, .. } = ack.access else {
        panic!("a stream was asked for");
    };
    file_data
}

/// Ask port 2 to check what waits.
async fn validate(peer: &Client) -> Result<(), Error> {
    let command = NetworkPortCommand::VALIDATE_CHANGES.to_raw() as u8;
    let property = PropertyIdentifier::COMMAND;
    let octets = vec![0x91, command];
    bounded(peer.write_property(&VMAC, port(), property, None, octets, None)).await
}

async fn activate(peer: &Client) -> Result<(), Error> {
    let state = ReinitializedState::ACTIVATE_CHANGES;
    bounded(peer.reinitialize_device(&VMAC, state, Some(PASSWORD.into()))).await
}

/// One property of port 2, read by the peer, as encoded.
async fn read(peer: &Client, property: PropertyIdentifier) -> Vec<u8> {
    let ack = bounded(peer.read_property(&VMAC, port(), property, None)).await;
    ack.unwrap().property_value.to_vec()
}

/// Whether the request the File of slot 3 holds asks for `name`.
async fn requests(peer: &Client, name: &str) -> bool {
    let request = CertificateSigningRequestDer::from_pem_slice(&holds(peer, 3).await).unwrap();
    let mut windows = request.as_ref().windows(name.len());
    windows.any(|octets| octets == name.as_bytes())
}

/// An address that stays while the hub behind it changes: each connection
/// to it goes to the hub at `target` then, octet for octet.
async fn relay(target: SocketAddr) -> (SocketAddr, Arc<StdMutex<SocketAddr>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let target = Arc::new(StdMutex::new(target));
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

/// The whole path of a change. The device is given a certificate of the
/// first CA and trusts that CA alone. A peer on its hub writes it a
/// certificate of the second CA for the same key, and that CA into the
/// free issuer File, has the port check them, and activates them: the
/// device connects again. The hub then gives way, behind the address the
/// device dials, to one that the device would refuse on what it was given,
/// and that would refuse the device: its certificate is the second CA's,
/// whose clients alone it takes. The device joins it, and the request its port
/// serves asks for the new certificate's name. Started again from what it
/// was given first, the device joins that hub on its first dial: the
/// stored set is what it runs.
#[tokio::test]
async fn a_peer_moves_a_device_at_24_to_another_ca() {
    let site = Site::new();
    let mut hub = site.hub(&site.first, &[&site.first, &site.second]).await;
    let (at, behind) = relay(hub.local_addr().unwrap()).await;
    let store = Arc::new(Store::default());
    let start = async || {
        let key = site.node.key().der();
        let given = ScNodeTlsConfig::from_der(vec![site.first.der()], vec![site.node.der()], key);
        let builder = site
            .claiming(at, &store)
            .tls_config(given.unwrap())
            .policy(FnPolicy::new().sc_port_change(|context| context.port == 2));
        let server: Server = bounded(builder.build()).await.unwrap();
        server
    };
    let mut server = start().await;
    assert!(server.sc_port_activation().activates());
    let peer = site.peer(at).await;
    let pending = PropertyIdentifier::CHANGES_PENDING;
    let name = "node-of-the-second-ca";
    assert_eq!(holds(&peer, 0).await, site.node.pem().into_bytes());
    assert_eq!(holds(&peer, 2).await, b"");
    assert!(requests(&peer, "node").await);

    let renewed = site.second.certify(site.node.key(), Spec::names([name]));
    replace(&peer, 0, &renewed.pem()).await.unwrap();
    put(&peer, 2, &site.second.pem()).await.unwrap();
    assert_eq!(read(&peer, pending).await, [0x11]);
    validate(&peer).await.unwrap();
    let verdict = PropertyIdentifier::COMMAND_VALIDATION_RESULT;
    let verdict = decode_health(&read(&peer, verdict).await, 0).unwrap().0;
    let success = (ErrorClass::OBJECT, ErrorCode::SUCCESS);
    assert_eq!(verdict.result, success, "{verdict:?}");
    assert!(!requests(&peer, name).await, "nothing is in force yet");
    let before = connected_from(&hub).await.unwrap();
    activate(&peer).await.unwrap();
    wait_until("the device connects again", async || {
        connected_from(&hub).await.is_some_and(|now| now != before)
    })
    .await;
    let stored = store.stored(port()).unwrap();
    assert_eq!(stored.operational_certificate, renewed.pem().into_bytes());
    bounded(peer.stop()).await.unwrap();
    let second = site.hub(&site.second, &[&site.second]).await;
    *behind.lock().unwrap() = second.local_addr().unwrap();
    bounded(hub.stop()).await;

    let hub = second;
    wait_until("the device is on the second CA's hub", async || {
        connected_from(&hub).await.is_some()
    })
    .await;
    let peer = site.peer(at).await;
    assert_eq!(holds(&peer, 0).await, renewed.pem().into_bytes());
    assert_eq!(holds(&peer, 2).await, site.second.pem().into_bytes());
    assert!(requests(&peer, name).await);
    assert_eq!(read(&peer, pending).await, [0x10]);

    bounded(server.stop()).await.unwrap();
    wait_until("the device left", async || {
        connected_from(&hub).await.is_none()
    })
    .await;
    let mut server = start().await;
    assert!(connected_from(&hub).await.is_some());
    assert_eq!(holds(&peer, 0).await, renewed.pem().into_bytes());
    assert!(requests(&peer, name).await);
    bounded(server.stop()).await.unwrap();
    bounded(peer.stop()).await.unwrap();
}

/// What the first start saved to prove the storage is no set anyone
/// activated: the configuration decides again at the next one. A CA taken
/// out of it is refused from then on, a certificate renewed for the same
/// key runs, and so does one for a new key. Once a peer has activated a
/// change, that set runs in place of whatever the configuration names, and
/// the start says so; a configuration with another key is then refused.
#[tokio::test]
async fn a_changed_configuration_runs_until_a_change_is_activated() {
    let (spy, _guard) = WarnSpy::install();
    let site = Site::new();
    let store = Arc::new(Store::default());
    let start = async |at: SocketAddr, tls: ScNodeTlsConfig| {
        let builder = site
            .claiming(at, &store)
            .tls_config(tls)
            .policy(FnPolicy::new().sc_port_change(|_| true));
        bounded(builder.build()).await.map_err(Error::from)
    };
    let given = |ca: &Ca, pem: &str, of: &Leaf| {
        let leaf = rustls::pki_types::CertificateDer::from_pem_slice(pem.as_bytes()).unwrap();
        ScNodeTlsConfig::from_der(vec![ca.der()], vec![leaf], of.key().der()).unwrap()
    };
    let first = site.hub(&site.first, &[&site.first]).await;
    let mut server = start(
        first.local_addr().unwrap(),
        given(&site.first, &site.node.pem(), &site.node),
    )
    .await
    .unwrap();
    bounded(server.stop()).await.unwrap();
    assert_eq!(
        store.stored(port()).unwrap().certificates_origin,
        ScPortOrigin::Configured
    );

    // The first CA is taken out of the configuration: its hub is refused.
    let renewed = (site
        .second
        .certify(site.node.key(), Spec::names(["renewed"])))
    .pem();
    let (old, counts) = counting_hub(&site.first).await;
    let moved = || given(&site.second, &renewed, &site.node);
    assert!(start(old, moved()).await.is_err());
    wait_until("the dial to the first CA's hub", async || {
        counts[0].load(Ordering::SeqCst) == 1
    })
    .await;
    assert_eq!(counts[1].load(Ordering::SeqCst), 0, "still trusted");

    let hub = site.hub(&site.second, &[&site.second]).await;
    let at = hub.local_addr().unwrap();
    let peer = site.peer(at).await;
    let other = site.second.leaf(Spec::names(["another-key"]));
    let new_key = || given(&site.second, &other.pem(), &other);
    for (tls, runs) in [
        (moved(), &renewed),
        (new_key(), &other.pem()),
        (moved(), &renewed),
    ] {
        let mut server = start(at, tls).await.unwrap();
        assert_eq!(holds(&peer, 0).await, runs.as_bytes());
        assert_eq!(holds(&peer, 1).await, site.second.pem().into_bytes());
        assert_eq!(
            store.stored(port()).unwrap().certificates_origin,
            ScPortOrigin::Configured
        );
        bounded(server.stop()).await.unwrap();
    }
    let ignored = |spy: &WarnSpy| {
        let said = spy.warnings().into_iter();
        said.filter(|said| said.message.contains("the configured ones are ignored"))
            .count()
    };
    assert_eq!(ignored(&spy), 0, "{:?}", spy.warnings());

    let mut server = start(at, moved()).await.unwrap();
    let activated = site
        .second
        .certify(site.node.key(), Spec::names(["activated"]));
    replace(&peer, 0, &activated.pem()).await.unwrap();
    let before = connected_from(&hub).await.unwrap();
    activate(&peer).await.unwrap();
    wait_until("the device connects again", async || {
        connected_from(&hub).await.is_some_and(|now| now != before)
    })
    .await;
    bounded(server.stop()).await.unwrap();
    assert_eq!(
        store.stored(port()).unwrap().certificates_origin,
        ScPortOrigin::Changed
    );
    let mut server = start(at, moved()).await.unwrap();
    assert_eq!(holds(&peer, 0).await, activated.pem().into_bytes());
    assert_eq!(ignored(&spy), 1, "{:?}", spy.warnings());
    bounded(server.stop()).await.unwrap();
    let Err(refused) = start(at, new_key()).await else {
        panic!("the activated certificate is not for this key");
    };
    let said = refused.to_string();
    assert!(
        said.contains("correct or clear the port's storage"),
        "{said}"
    );
    bounded(peer.stop()).await.unwrap();
}

/// A tool on Windows may write a certificate with `\r\n` line ends. It is
/// served as written, it runs, and at the next start it is the same
/// certificate as the one the configuration was brought in line with:
/// nothing says that they differ.
#[tokio::test]
async fn line_ends_make_no_other_certificate() {
    let (spy, _guard) = WarnSpy::install();
    let site = Site::new();
    let store = Arc::new(Store::default());
    let hub = site.hub(&site.second, &[&site.second]).await;
    let at = hub.local_addr().unwrap();
    let key = || site.node.key().der();
    let given = |leaf| ScNodeTlsConfig::from_der(vec![site.second.der()], vec![leaf], key());
    let start = async |tls: ScNodeTlsConfig| {
        let builder = site.claiming(at, &store).tls_config(tls);
        let builder = builder.policy(FnPolicy::new().sc_port_change(|_| true));
        bounded(builder.build()).await.unwrap()
    };
    let certify = |name| (site.second).certify(site.node.key(), Spec::names([name]));
    let renewed = certify("renewed");
    let written = renewed.pem().replace('\n', "\r\n");

    let mut server = start(given(certify("node").der()).unwrap()).await;
    let peer = site.peer(at).await;
    replace(&peer, 0, &written).await.unwrap();
    let before = connected_from(&hub).await.unwrap();
    activate(&peer).await.unwrap();
    wait_until("the device connects again", async || {
        connected_from(&hub).await.is_some_and(|now| now != before)
    })
    .await;
    bounded(server.stop()).await.unwrap();

    let mut server = start(given(renewed.der()).unwrap()).await;
    assert_eq!(holds(&peer, 0).await, written.as_bytes());
    let stored = store.stored(port()).unwrap();
    assert_eq!(stored.certificates_origin, ScPortOrigin::Changed);
    let said = spy.warnings();
    let differ = |said: &str| said.contains("the configured ones are ignored");
    assert!(!said.iter().any(|said| differ(&said.message)), "{said:?}");
    bounded(server.stop()).await.unwrap();
    bounded(peer.stop()).await.unwrap();
}

/// A CA that a peer takes away is refused from the activation on, though
/// the configuration still names it: the running device dials that CA's
/// hub and completes no handshake with it, and neither does the next
/// start. The same configuration without the change does.
#[tokio::test]
async fn a_ca_a_peer_took_away_stays_refused() {
    let site = Site::new();
    let (old, counts) = counting_hub(&site.first).await;
    let mut hub = site.hub(&site.second, &[&site.second]).await;
    let (at, behind) = relay(hub.local_addr().unwrap()).await;
    let node = site.second.certify(site.node.key(), Spec::names(["node"]));
    let start = async |at: SocketAddr, store: &Arc<Store>| {
        let cas = vec![site.first.der(), site.second.der()];
        let tls = ScNodeTlsConfig::from_der(cas, vec![node.der()], site.node.key().der());
        let builder = site
            .claiming(at, store)
            .tls_config(tls.unwrap())
            .policy(FnPolicy::new().sc_port_change(|_| true));
        bounded(builder.build()).await
    };
    assert!(start(old, &Arc::default()).await.is_err(), "it is no hub");
    wait_until("the configured trust's handshake", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;

    let store = Arc::new(Store::default());
    let mut server = start(at, &store).await.unwrap();
    let peer = site.peer(at).await;
    assert_eq!(holds(&peer, 1).await, site.first.pem().into_bytes());
    let size = PropertyIdentifier::FILE_SIZE;
    let cut = peer.write_property(&VMAC, file(1), size, None, vec![0x21, 0], None);
    bounded(cut).await.unwrap();
    activate(&peer).await.unwrap();
    assert_eq!(store.stored(port()).unwrap().issuer_certificates[0], b"");
    bounded(peer.stop()).await.unwrap();

    let dials = || counts[0].load(Ordering::SeqCst);
    let begun = dials();
    *behind.lock().unwrap() = old;
    bounded(hub.stop()).await;
    wait_until("two dials to the first CA's hub", async || {
        dials() >= begun + 2
    })
    .await;
    assert_eq!(counts[1].load(Ordering::SeqCst), 1, "it was trusted again");
    bounded(server.stop()).await.unwrap();

    let begun = dials();
    assert!(start(at, &store).await.is_err());
    wait_until("the next start's dial", async || dials() > begun).await;
    assert_eq!(counts[1].load(Ordering::SeqCst), 1, "a restart trusted it");
}

/// Three starts, the second with the port lending a hub, which runs the
/// certificates its link is given: the change a peer made before it is in
/// storage through that start, so the CA the peer took away is refused at
/// the third though the configuration names it still. With no change made,
/// the same start saves what it runs as the configuration's, so a CA taken
/// out of the configuration is refused at the third. Either way the third
/// start's dial reaches that CA's hub and completes no handshake.
#[tokio::test]
async fn a_start_that_lends_a_hub_brings_no_ca_back() {
    let site = Site::new();
    let hub = site.hub(&site.second, &[&site.second]).await;
    let at = hub.local_addr().unwrap();
    let node = site.second.certify(site.node.key(), Spec::names(["node"]));
    let given = |cas: &[&Ca]| {
        let cas = cas.iter().map(|ca| ca.der()).collect();
        ScNodeTlsConfig::from_der(cas, vec![node.der()], site.node.key().der()).unwrap()
    };
    let both = || given(&[&site.first, &site.second]);
    let start = async |at: SocketAddr, store: &Arc<Store>, tls, lends_hub: bool| {
        let mut builder = site.claiming(at, store);
        if lends_hub {
            let mut entry = NetworkPortEntry::sc(2, 20, VMAC);
            let lent = bacnet_objects::network_port::ScHubFunction::new(Arc::new(Hub));
            entry = entry.with_sc_profile(ScPortProfile::default().with_hub_function(lent));
            let identity = DeviceIdentity::new(2852, 0)
                .unwrap()
                .with_device_uuid(sc_builder::TEST_DEVICE_UUID)
                .with_protocol_revision(ProtocolRevision::R24)
                .with_network_port(entry)
                .unwrap();
            builder = builder.device(identity);
        }
        let builder = (builder.tls_config(tls)).policy(FnPolicy::new().sc_port_change(|_| true));
        bounded(builder.build()).await
    };
    let first = site.first.pem().into_bytes();
    let second = site.second.pem().into_bytes();
    let configured = [first.clone(), second.clone()];

    for changes in [true, false] {
        let store = Arc::new(Store::default());
        let mut server = start(at, &store, both(), false).await.unwrap();
        let peer = site.peer(at).await;
        if changes {
            let size = PropertyIdentifier::FILE_SIZE;
            let cut = peer.write_property(&VMAC, file(1), size, None, vec![0x21, 0], None);
            bounded(cut).await.unwrap();
            let before = connected_from(&hub).await.unwrap();
            activate(&peer).await.unwrap();
            wait_until("the device connects again", async || {
                connected_from(&hub).await.is_some_and(|now| now != before)
            })
            .await;
        }
        let left = store.stored(port()).unwrap();
        let (origin, issuers) = match changes {
            true => (ScPortOrigin::Changed, [Vec::new(), second.clone()]),
            false => (ScPortOrigin::Configured, configured.clone()),
        };
        assert_eq!(left.certificates_origin, origin);
        assert_eq!(left.issuer_certificates, issuers);
        assert_eq!(left.settings_origin, ScPortOrigin::Configured);
        bounded(server.stop()).await.unwrap();

        let saves = store.saves();
        let mut server = start(at, &store, both(), true).await.unwrap();
        assert_eq!(
            store.saves(),
            saves + 2,
            "before the dial, and at the start"
        );
        assert_eq!(holds(&peer, 1).await, first, "it runs its link's");
        assert_eq!(store.stored(port()).unwrap(), left, "storage keeps its own");
        bounded(server.stop()).await.unwrap();
        bounded(peer.stop()).await.unwrap();

        let (old, counts) = counting_hub(&site.first).await;
        let tls = match changes {
            true => both(),
            false => given(&[&site.second]),
        };
        assert!(start(old, &store, tls, false).await.is_err());
        wait_until("the dial to the first CA's hub", async || {
            counts[0].load(Ordering::SeqCst) == 1
        })
        .await;
        assert_eq!(counts[1].load(Ordering::SeqCst), 0, "it was trusted again");
        let held = store.stored(port()).unwrap();
        assert_eq!(held.certificates_origin, origin);
        assert!(!held.issuer_certificates.contains(&first));
    }
}

/// With no policy for SC port changes, the same peer, who has the
/// password, is refused each write and each Command, and an activation
/// finds nothing waiting: the device stays on its connection, its Files
/// and storage as its start left them.
#[tokio::test]
async fn without_a_policy_the_same_peer_changes_nothing() {
    let site = Site::new();
    let hub = site.hub(&site.first, &[&site.first, &site.second]).await;
    let at = hub.local_addr().unwrap();
    let store = Arc::new(Store::default());
    let mut server = bounded(site.claiming(at, &store).build()).await.unwrap();
    let peer = site.peer(at).await;
    let kept = store.stored(port()).unwrap();

    let renewed = site.second.certify(site.node.key(), Spec::names(["node"]));
    let denied = |refused: Result<(), Error>| match refused {
        Err(Error::Remote(RemoteError::Error { class, code })) => {
            let request_denied = ErrorCode::SERVICE_REQUEST_DENIED;
            assert_eq!((class, code), (ErrorClass::SERVICES, request_denied));
        }
        other => panic!("a service request denied, not {other:?}"),
    };
    denied(replace(&peer, 0, &renewed.pem()).await);
    denied(put(&peer, 0, &renewed.pem()).await);
    denied(replace(&peer, 1, &site.second.pem()).await);
    denied(validate(&peer).await);
    activate(&peer).await.unwrap();

    assert_eq!(
        read(&peer, PropertyIdentifier::CHANGES_PENDING).await,
        [0x10]
    );
    assert_eq!(holds(&peer, 0).await, site.node.pem().into_bytes());
    assert_eq!(holds(&peer, 1).await, site.first.pem().into_bytes());
    assert_eq!(store.stored(port()).unwrap(), kept);
    assert_eq!(bounded(hub.status()).await.client_count, 2);
    bounded(server.stop()).await.unwrap();
    bounded(peer.stop()).await.unwrap();
}

/// Each piece of the claim missing alone refuses the build, in its own
/// words, before any connection; with every piece, the build gets as far
/// as the hub.
#[tokio::test]
async fn each_missing_piece_refuses_the_build_at_24_before_any_connection() {
    let site = Site::new();
    let (hub, counts) = counting_hub(&site.first).await;
    let store = Arc::new(Store::default());
    let full = || site.claiming(hub, &store);

    let key = || site.node.key().der();
    let middle = site.first.intermediate(Spec::new());
    let issued = middle.certify(site.node.key(), Spec::names(["node"]));
    let chained = vec![issued.der(), middle.der()];
    let chained = ScNodeTlsConfig::from_der(vec![site.first.der()], chained, key()).unwrap();
    let cas = vec![site.first.der(), site.second.der(), Ca::new().der()];
    let three = ScNodeTlsConfig::from_der(cas, vec![site.node.der()], key()).unwrap();
    let mut unstored = full();
    unstored.config.sc_port_persistence = None;
    let mut unanswered = full();
    unanswered.config.on_reinitialize = None;
    unanswered.config.reinit_password = None;
    let never = ScReconnectConfig {
        max_retries: Some(0),
        ..reconnect()
    };
    for (builder, why) in [
        (unstored, "has no storage for the port"),
        (unanswered, "has no ReinitializeDevice handler"),
        (full().reconnect(never), "does not reconnect"),
        (full().heartbeat_interval_ms(30_500), "30.5s"),
        (full().tls_config(chained), "intermediate"),
        (full().tls_config(three), "CA"),
    ] {
        let Err(error) = bounded(builder.build()).await else {
            panic!("refused: {why}");
        };
        let said = Error::from(error).to_string();
        let claim = "BACnet/SC port 2 can't claim protocol revision 24";
        assert!(said.contains(claim), "{said}");
        assert!(said.contains(why), "{why}: {said}");
    }
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);
    assert_eq!(store.saves(), 0);

    assert!(bounded(full().build()).await.is_err());
    wait_until("the handshake with every piece there", async || {
        counts[1].load(Ordering::SeqCst) == 1
    })
    .await;
}

/// Storage that can never make a save durable refuses the claim before any
/// connection, in the storage's words and with the way out, and hands the
/// database back. A save that fails for now does not: the device joins its
/// hub with its port read-only, or with its changes on when the fault had
/// passed by then. At 23 the same storage is never asked.
#[tokio::test]
async fn storage_that_can_never_keep_a_change_refuses_the_build_at_24() {
    let site = Site::new();
    let (counted, counts) = counting_hub(&site.first).await;
    let never = Arc::new(Store::never_durable("the medium is a ROM"));
    let Err(refused) = bounded(site.claiming(counted, &never).build()).await else {
        panic!("storage that can never keep a change was taken");
    };
    let (error, db) = refused.into_parts();
    let said = error.to_string();
    for part in [
        "BACnet/SC port 2 can't claim protocol revision 24",
        "can never make a save durable (the medium is a ROM)",
        "give the server other storage",
        "revision 23",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(db.is_some(), "the database comes back");
    assert_eq!(counts[0].load(Ordering::SeqCst), 0);
    assert_eq!(never.saves(), 1);

    let mut hub = site.hub(&site.first, &[&site.first]).await;
    let at = hub.local_addr().unwrap();
    for (failing, activates) in [([1, 2], false), ([1, 1], true)] {
        let store = Arc::new(Store::default());
        store.fail(&failing);
        let mut server: Server = bounded(site.claiming(at, &store).build()).await.unwrap();
        let activation = server.sc_port_activation();
        assert_eq!(activation.activates(), activates, "{activation:?}");
        assert_eq!(store.saves(), 2, "before the dial, and at the start");
        bounded(server.stop()).await.unwrap();
        wait_until("the device left", async || {
            connected_from(&hub).await.is_none()
        })
        .await;
    }

    let mut below = site.claiming(at, &never);
    let device = std::mem::take(&mut below.config.device);
    let below = below.device(device.with_protocol_revision(ProtocolRevision::R23));
    let mut server: Server = bounded(below.build()).await.unwrap();
    assert_eq!(never.saves(), 1, "asked at 23");
    bounded(server.stop()).await.unwrap();
    bounded(hub.stop()).await;
}

/// The save before the first dial keeps what storage held as it was: a
/// change stays a change, so a dial that fails leaves no configured set in
/// its place. With nothing stored it keeps what the builder was given,
/// marked as the configuration's, and the next start decides again.
#[tokio::test]
async fn the_save_before_the_dial_keeps_the_mark() {
    let site = Site::new();
    let (hub, _counts) = counting_hub(&site.first).await;
    let changed = site.stored([&site.second, &site.first]);
    let store = Arc::new(Store::default());
    store.put(port(), changed.clone());
    assert!(bounded(site.claiming(hub, &store).build()).await.is_err());
    assert_eq!(store.saves(), 1);
    assert_eq!(store.stored(port()).unwrap(), changed);

    let store = Arc::new(Store::default());
    assert!(bounded(site.claiming(hub, &store).build()).await.is_err());
    let given = ScPortSnapshot::new(
        ScPortOrigin::Configured,
        site.node.pem().into_bytes(),
        [&site.first, &site.second].map(|ca| ca.pem().into_bytes()),
        ScPortOrigin::Configured,
        false,
        false,
    );
    assert_eq!(store.stored(port()).unwrap(), given);
}
