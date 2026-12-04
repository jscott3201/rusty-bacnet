//! The TLS session report, live (#2871): what a node reads about its hub
//! connection, what a hub lists and counts for its registered clients, and
//! how large the report is when a client presents a long certificate list.
#![cfg(feature = "sc-tls")]

#[path = "support/sc_kx.rs"]
mod sc_kx;

use std::sync::Arc;

use bacnet_transport::sc::{ScPeerChainLimit, WebSocketPort};
use bacnet_transport::sc_hub::ScHub;
use bacnet_transport::sc_tls::{
    MAX_PRESENTED, ScCertificateAlgorithms, ScCipherSuite, ScHandshakeKind,
    ScKeyExchangeGroup as Group, ScKeyExchangeKind, ScKeyExchangePolicy as Policy,
    ScLeafAuthenticationKind, ScPublicKeyAlgorithm, ScSignatureAlgorithm, ScSignatureScheme,
    ScTlsSession, ScTlsSide, ScTlsVersion,
};
use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::CertificateDer;
use sc_kx::*;
use tokio_tungstenite::tungstenite::Message;

/// Every certificate of the test site is a P-256 key under a P-256 CA.
const SITE_LEAF: ScCertificateAlgorithms = ScCertificateAlgorithms::new(
    ScPublicKeyAlgorithm::EcP256,
    ScSignatureAlgorithm::EcdsaSha256,
);

/// What a P-256 key signs a TLS 1.3 handshake with (#2904).
const SITE_SIGNATURE: Option<ScSignatureScheme> = Some(ScSignatureScheme::EcdsaSecp256r1Sha256);

/// Register `peer` with the hub as `vmac`: a Connect-Request, answered by a
/// Connect-Accept (Annex AB.6.2). The frame is the fixed header (function,
/// control flags, message id) and the VMAC, device UUID and two maximum
/// lengths.
async fn register(peer: &mut Peer, vmac: [u8; 6]) {
    let answer = connect_request(peer, vmac, [vmac[0]; 16]).await;
    assert_eq!(answer, 0x07, "not a Connect-Accept");
}

/// Send a Connect-Request for `vmac` and `uuid`; the function code of the
/// hub's answer (0x07 Connect-Accept, 0x00 BVLC-Result).
async fn connect_request(peer: &mut Peer, vmac: [u8; 6], uuid: [u8; 16]) -> u8 {
    let mut request = vec![0x06, 0x00, 0x00, 0x01];
    request.extend_from_slice(&vmac);
    request.extend_from_slice(&uuid);
    request.extend_from_slice(&1497u16.to_be_bytes());
    request.extend_from_slice(&1497u16.to_be_bytes());
    peer.send(Message::Binary(request.into())).await.unwrap();
    bounded(peer.next()).await.unwrap().unwrap().into_data()[0]
}

async fn counts(hub: &ScHub) -> (usize, usize, usize) {
    let status = hub.status().await;
    (
        status.client_count,
        status.hybrid_sessions,
        status.classical_sessions,
    )
}

/// What a session report holds on the heap and inline, from its public
/// parts.
fn kept_bytes(session: &ScTlsSession) -> usize {
    let text = |entry: &ScCertificateAlgorithms| {
        let key = match &entry.public_key {
            ScPublicKeyAlgorithm::Other(oid) => oid.as_str().len(),
            _ => 0,
        };
        let signature = match &entry.signature {
            ScSignatureAlgorithm::Other(oid) => oid.as_str().len(),
            _ => 0,
        };
        key + signature
    };
    std::mem::size_of::<ScTlsSession>()
        + std::mem::size_of_val(session.presented())
        + text(session.leaf())
        + session.presented().iter().map(text).sum::<usize>()
}

/// A node reads the whole report of its hub connection: from the peer
/// information, and the same object from the port's link report. A second
/// dial resumes, and says so.
#[tokio::test]
async fn a_node_reads_what_its_hub_connection_negotiated() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    let node = site.node();

    let first = dial(addr, node.clone()).await.unwrap();
    let session = first.peer_info().session();
    assert_eq!(session.side(), ScTlsSide::Dialled);
    assert_eq!(session.key_exchange_policy(), Policy::PreferHybrid);
    assert_eq!(session.handshake(), ScHandshakeKind::Full);
    assert_eq!(session.hello_retry(), Some(false));
    assert_eq!(session.version(), Some(ScTlsVersion::Tls13));
    assert_eq!(session.cipher_suite(), Some(ScCipherSuite::Aes256GcmSha384));
    assert_eq!(session.key_exchange(), Some(Group::X25519Mlkem768));
    assert_eq!(session.key_exchange_kind(), ScKeyExchangeKind::Hybrid);
    assert_eq!(session.leaf(), &SITE_LEAF);
    assert_eq!(
        session.leaf_authentication_kind(),
        ScLeafAuthenticationKind::LeafClassical
    );
    assert!(session.presented().is_empty());
    assert_eq!(session.presented_omitted(), 0);
    assert_eq!(session.peer_chain_limit(), ScPeerChainLimit::DEFAULT);
    assert_eq!(session.peer_signature_scheme(), SITE_SIGNATURE);

    let link = first.link_tls().unwrap();
    assert!(Arc::ptr_eq(link.session().unwrap(), session));
    assert_eq!(link.key_exchange(), session.key_exchange());
    assert_eq!(link.key_exchange_policy(), session.key_exchange_policy());

    let second = dial(addr, node).await.unwrap();
    let resumed = second.peer_info().session();
    assert_eq!(resumed.handshake(), ScHandshakeKind::Resumed);
    assert_eq!(resumed.hello_retry(), None);
    assert_eq!(resumed.key_exchange(), Some(Group::X25519Mlkem768));
    // The certificates of the session it resumed.
    assert_eq!(resumed.leaf(), &SITE_LEAF);
    // No CertificateVerify on a resumed connection: none observed (#2904).
    assert_eq!(resumed.peer_signature_scheme(), None);
    assert_eq!(resumed.peer_chain_limit(), ScPeerChainLimit::DEFAULT);
}

/// Each end's session keeps the peer chain limit of the configuration that
/// made it (#2902): a configuration built later with another limit makes
/// sessions that report that one, and changes nothing a session made before
/// reports. The hub's sessions report the hub's own limit.
#[tokio::test]
async fn a_session_keeps_the_chain_limit_it_was_made_under() {
    let site = Site::new();
    let limit = |count| ScPeerChainLimit::new(count).unwrap();
    let hub_tls = site.hub().with_peer_chain_limit(limit(5)).unwrap();
    let hub = start_hub(hub_tls).await;
    let addr = hub.local_addr().unwrap();
    let node = site.node().with_peer_chain_limit(limit(3)).unwrap();

    let first = dial(addr, node.clone()).await.unwrap();
    let made = Arc::clone(first.peer_info().session());
    assert_eq!(made.peer_chain_limit(), limit(3));

    // The configuration changes after the connection was made.
    let changed = node.with_peer_chain_limit(limit(7)).unwrap();
    let second = dial(addr, changed).await.unwrap();
    let later = second.peer_info().session();
    assert_eq!(later.peer_chain_limit(), limit(7));
    // A rebuilt configuration starts a new session cache: a full handshake.
    assert_eq!(later.handshake(), ScHandshakeKind::Full);
    assert_eq!(made.peer_chain_limit(), limit(3));
    let link = first.link_tls().unwrap();
    assert_eq!(link.session().unwrap().peer_chain_limit(), limit(3));

    let client = site.raw_client(vec![kx::X25519MLKEM768]);
    let mut peer = upgrade(raw_dial(addr, client).await.unwrap(), addr)
        .await
        .unwrap();
    register(&mut peer, [0xc3; 6]).await;
    assert_eq!(hub.sessions().await[0].tls.peer_chain_limit(), limit(5));
}

/// A client that resumes its session with the hub sends no CertificateVerify
/// on the new connection: the hub's session for it reports no signature
/// scheme, beside the one its full handshake reported (#2904).
#[tokio::test]
async fn a_resumed_client_session_at_the_hub_reports_no_signature() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    let client = site.raw_client(vec![kx::X25519MLKEM768]);

    let mut full = upgrade(raw_dial(addr, client.clone()).await.unwrap(), addr)
        .await
        .unwrap();
    register(&mut full, [0xa1; 6]).await;
    let tls = raw_dial(addr, client).await.unwrap();
    assert_eq!(raw_outcome(&tls).1, rustls::HandshakeKind::Resumed);
    let mut resumed = upgrade(tls, addr).await.unwrap();
    register(&mut resumed, [0xb2; 6]).await;

    let mut sessions = hub.sessions().await;
    sessions.sort_by_key(|session| session.vmac);
    assert_eq!(sessions.len(), 2);
    let (full, resumed) = (&sessions[0].tls, &sessions[1].tls);
    assert_eq!(full.handshake(), ScHandshakeKind::Full);
    assert_eq!(full.peer_signature_scheme(), SITE_SIGNATURE);
    assert_eq!(resumed.handshake(), ScHandshakeKind::Resumed);
    assert_eq!(resumed.peer_signature_scheme(), None);
    assert_eq!(resumed.leaf(), &SITE_LEAF);
    assert_eq!(resumed.peer_chain_limit(), ScPeerChainLimit::DEFAULT);
}

/// The hub lists one session per registered client and counts them by
/// kind; the counts follow a client that leaves. A client whose first key
/// share was not for the group the hub chose shows the retry.
#[tokio::test]
async fn a_hub_lists_and_counts_its_clients_sessions() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    assert_eq!(counts(&hub).await, (0, 0, 0));
    assert!(hub.sessions().await.is_empty());

    // An upgraded connection that has not registered is in no list.
    let retried = site.raw_client(vec![kx::X25519, kx::X25519MLKEM768]);
    let mut hybrid = upgrade(raw_dial(addr, retried).await.unwrap(), addr)
        .await
        .unwrap();
    assert!(hub.sessions().await.is_empty());
    assert_eq!(counts(&hub).await, (0, 0, 0));

    register(&mut hybrid, [0xa1; 6]).await;
    let classical_only = site.raw_client(vec![kx::SECP256R1]);
    let mut classical = upgrade(raw_dial(addr, classical_only).await.unwrap(), addr)
        .await
        .unwrap();
    register(&mut classical, [0xb2; 6]).await;
    assert_eq!(counts(&hub).await, (2, 1, 1));

    let mut sessions = hub.sessions().await;
    sessions.sort_by_key(|session| session.vmac);
    assert_eq!(sessions.len(), 2);
    let (first, second) = (&sessions[0], &sessions[1]);
    assert_eq!((first.vmac, first.device_uuid), ([0xa1; 6], [0xa1; 16]));
    assert_eq!((second.vmac, second.device_uuid), ([0xb2; 6], [0xb2; 16]));
    assert!(first.peer_address.ip().is_loopback());
    assert_ne!(first.peer_address, second.peer_address);

    assert_eq!(first.tls.side(), ScTlsSide::Accepted);
    assert_eq!(first.tls.key_exchange_policy(), Policy::PreferHybrid);
    assert_eq!(first.tls.key_exchange(), Some(Group::X25519Mlkem768));
    assert_eq!(first.tls.handshake(), ScHandshakeKind::Full);
    assert_eq!(first.tls.hello_retry(), Some(true));
    assert_eq!(first.tls.version(), Some(ScTlsVersion::Tls13));
    assert_eq!(first.tls.leaf(), &SITE_LEAF);
    assert_eq!(first.tls.peer_signature_scheme(), SITE_SIGNATURE);
    assert_eq!(second.tls.peer_signature_scheme(), SITE_SIGNATURE);
    assert_eq!(first.tls.peer_chain_limit(), ScPeerChainLimit::DEFAULT);
    assert_eq!(second.tls.key_exchange(), Some(Group::Secp256r1));
    assert_eq!(second.tls.hello_retry(), Some(false));
    assert_eq!(second.tls.key_exchange_kind(), ScKeyExchangeKind::Classical);

    // A snapshot outlives its client and keeps nothing of it alive.
    let kept = Arc::clone(&first.tls);
    drop(hybrid);
    until("the hybrid client is unregistered", || async {
        counts(&hub).await == (1, 0, 1)
    })
    .await;
    assert_eq!(hub.sessions().await.len(), 1);
    assert_eq!(kept.key_exchange(), Some(Group::X25519Mlkem768));
    drop(classical);
    until("the classical client is unregistered", || async {
        counts(&hub).await == (0, 0, 0)
    })
    .await;
    assert!(hub.sessions().await.is_empty());
}

/// A registration that replaces another keeps the list and the counts
/// right: the same device on a new connection takes the place of its old
/// one (one session, counted under the new connection's kind, and still so
/// once the old connection has gone), and a VMAC already held by another
/// device is refused without touching either.
#[tokio::test]
async fn a_replaced_registration_keeps_the_counts_right() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    let dial_with = async |groups| {
        upgrade(raw_dial(addr, site.raw_client(groups)).await.unwrap(), addr)
            .await
            .unwrap()
    };

    let mut old = dial_with(vec![kx::X25519MLKEM768]).await;
    register(&mut old, [0xd4; 6]).await;
    assert_eq!(counts(&hub).await, (1, 1, 0));

    // Another device asks for the same VMAC: refused, nothing changes.
    let mut intruder = dial_with(vec![kx::SECP256R1]).await;
    let answer = connect_request(&mut intruder, [0xd4; 6], [0x99; 16]).await;
    assert_eq!(
        answer, 0x00,
        "a duplicate VMAC is answered by a BVLC-Result"
    );
    assert_eq!(counts(&hub).await, (1, 1, 0));
    assert_eq!(
        hub.sessions().await[0].tls.key_exchange(),
        Some(Group::X25519Mlkem768)
    );
    drop(intruder);

    // The same device (VMAC and UUID) on a classical connection replaces
    // its hybrid one: one session, now classical, as soon as it is accepted.
    let mut new = dial_with(vec![kx::SECP256R1]).await;
    register(&mut new, [0xd4; 6]).await;
    assert_eq!(counts(&hub).await, (1, 0, 1));
    let sessions = hub.sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].tls.key_exchange(), Some(Group::Secp256r1));

    // The replaced connection going away takes nothing with it.
    drop(old);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(counts(&hub).await, (1, 0, 1));
    assert_eq!(
        hub.sessions().await[0].tls.key_exchange(),
        Some(Group::Secp256r1)
    );

    // The same device under a new VMAC replaces again, hybrid this time.
    let mut moved = dial_with(vec![kx::X25519MLKEM768]).await;
    let answer = connect_request(&mut moved, [0xe5; 6], [0xd4; 16]).await;
    assert_eq!(answer, 0x07);
    assert_eq!(counts(&hub).await, (1, 1, 0));
    let sessions = hub.sessions().await;
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].vmac, [0xe5; 6]);
    drop(new);
    drop(moved);
    until("every client is unregistered", || async {
        counts(&hub).await == (0, 0, 0)
    })
    .await;
}

/// A client with a valid leaf may send more certificates, as many as the
/// hub's peer chain limit allows (#2891), at most 16: here 16 padded to
/// over 50 KB together, near the TLS library's cap on one handshake
/// message. The report decodes the leaf and the first few and counts the
/// rest, so the report stays under a kilobyte and holds no certificate.
/// This measures the report alone: the TLS library still holds the chain
/// it was sent, for the connection and in its resumption state.
#[tokio::test]
async fn a_long_presented_chain_gives_a_report_of_bounded_size() {
    let site = Site::new();
    let most = ScPeerChainLimit::new(ScPeerChainLimit::MAX).unwrap();
    let hub = start_hub(site.hub().with_peer_chain_limit(most).unwrap()).await;
    let addr = hub.local_addr().unwrap();

    // RSA certificates of another CA, nothing to do with the site, each
    // padded with names to about 3.5 KB.
    let other_key = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
    let names = (0..80).map(|i| format!("unrelated-{i:04}.elsewhere.example"));
    let mut other = rcgen::CertificateParams::new(names.collect::<Vec<_>>()).unwrap();
    other
        .distinguished_name
        .push(rcgen::DnType::CommonName, "unrelated");
    let other = other.self_signed(&other_key).unwrap().der().to_vec();
    let extras = ScPeerChainLimit::MAX - 1;
    assert!(extras > 2 * MAX_PRESENTED, "{extras}");

    let (leaf, key) = site.identity();
    let mut chain = vec![leaf];
    chain.extend(std::iter::repeat_n(
        CertificateDer::from(other.clone()),
        extras,
    ));
    let sent: usize = chain.iter().map(|der| der.len()).sum();
    // Over 50 KB, and within the library's 64 KiB less one byte, framing
    // included.
    assert!((50_000..60_000).contains(&sent), "{sent}");

    let default = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let identity = Arc::new(rustls::sign::SingleCertAndKey::from(
        rustls::sign::CertifiedKey::from_der(chain, key, &default).unwrap(),
    ));
    let client = rustls::ClientConfig::builder_with_provider(default)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(site.roots())
        .with_client_cert_resolver(identity);
    let mut peer = upgrade(raw_dial(addr, Arc::new(client)).await.unwrap(), addr)
        .await
        .expect("the unrelated certificates do not stop a valid leaf");
    register(&mut peer, [0xc3; 6]).await;

    let sessions = hub.sessions().await;
    let session = &sessions[0].tls;
    // Authentication is the leaf's: the RSA certificates are only presented.
    assert_eq!(session.leaf(), &SITE_LEAF);
    assert_eq!(session.peer_chain_limit(), most);
    assert_eq!(session.peer_signature_scheme(), SITE_SIGNATURE);
    assert_eq!(session.presented().len(), MAX_PRESENTED);
    assert_eq!(
        usize::from(session.presented_omitted()),
        extras - MAX_PRESENTED
    );
    for entry in session.presented() {
        assert_eq!(entry.public_key, ScPublicKeyAlgorithm::Rsa { bits: 2048 });
        assert_eq!(entry.signature, ScSignatureAlgorithm::RsaPkcs1Sha256);
    }
    let kept = kept_bytes(session);
    assert!(kept < 1024, "the report is {kept} bytes for {sent} sent");
    assert_eq!(counts(&hub).await, (1, 1, 0));
}
