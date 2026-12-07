//! The direct listener's session list over real mutual TLS (#2887): one
//! entry per established accepted peer, never more than the accepted-peer
//! limit, gone when the peer or the listener is.

use std::net::SocketAddr;
use std::time::Duration;

use bytes::BytesMut;

use super::*;
use crate::sc::{
    ScConnection, ScKeyExchangeGroup, ScKeyExchangeKind, ScPeerChainLimit, ScSignatureScheme,
    ScTlsSide, WebSocketPort,
};
use crate::sc_frame::{ScFunction, ScMessage, decode_sc_message, encode_sc_message};
use crate::sc_tls::direct_accept::direct_accept_tests::TestCa;
use crate::sc_tls::{DirectAcceptConfig, TlsWebSocket};

const LISTENER_VMAC: [u8; 6] = [0xAA; 6];
const LISTENER_UUID: [u8; 16] = [9; 16];

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), future)
        .await
        .expect("a loopback step took more than 10 seconds")
}

async fn until(what: &str, check: impl Fn() -> bool) {
    for _ in 0..1000 {
        if check() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("never happened: {what}");
}

/// The listener's peer chain limit: not the default, so a session that
/// recorded the default instead shows (#2902).
const CHAIN_LIMIT: usize = 5;

async fn start(ca: &TestCa, limit: usize) -> DirectListener {
    let tls = ca
        .node_config(vec!["localhost".into(), "127.0.0.1".into()])
        .with_peer_chain_limit(ScPeerChainLimit::new(CHAIN_LIMIT).unwrap())
        .unwrap();
    let config = DirectAcceptConfig::new(
        "127.0.0.1:0".parse().unwrap(),
        LISTENER_VMAC,
        LISTENER_UUID,
        tls,
    )
    .with_max_established_peers(limit);
    bounded(DirectListener::start(config)).await.unwrap().0
}

/// A direct dial and Connect-Request as `vmac` and `uuid`: the listener's
/// answer, and the open link.
async fn connect(
    listener: &DirectListener,
    ca: &TestCa,
    vmac: [u8; 6],
    uuid: [u8; 16],
) -> (TlsWebSocket, ScMessage) {
    let tls = ca.node_config(vec!["node".into()]);
    connect_with(listener, tls, vmac, uuid).await
}

/// [`connect`], dialling with `tls`.
async fn connect_with(
    listener: &DirectListener,
    tls: crate::sc_tls::ScNodeTlsConfig,
    vmac: [u8; 6],
    uuid: [u8; 16],
) -> (TlsWebSocket, ScMessage) {
    let url = format!(
        "wss://localhost:{}/.bacnet/sc",
        listener.local_addr().port()
    );
    let ws = bounded(TlsWebSocket::connect_direct(&url, tls))
        .await
        .unwrap();
    let request = ScConnection::new(vmac, uuid).build_connect_request();
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &request);
    ws.send(buf.freeze()).await.unwrap();
    let reply = bounded(ws.recv()).await.unwrap();
    (ws, decode_sc_message(&reply).unwrap())
}

fn vmacs(listener: &DirectListener) -> Vec<[u8; 6]> {
    listener
        .sessions()
        .iter()
        .map(|session| session.vmac)
        .collect()
}

/// A node switch shares the table with its outbound peers: only the
/// established accepted ones are listed.
#[test]
fn a_shared_table_lists_only_established_accepted_peers() {
    use crate::sc::direct_membership::{Claim, DirectMembership, DirectRole, DirectSession};
    let table = std::sync::Arc::new(DirectMembership::default());
    let session = |port| DirectSession::for_tests(SocketAddr::from(([127, 0, 0, 1], port)));
    let reserve = |id: u8, role| {
        let reserved = table.reserve(
            Claim::unverified([id; 16], [id; 6]),
            LISTENER_UUID,
            LISTENER_VMAC,
            role,
            4,
        );
        reserved.unwrap().with_session(session(u16::from(id)))
    };
    let _outbound = reserve(1, DirectRole::Outbound).commit();
    let _accepted = reserve(2, DirectRole::Accepted).commit();
    let _pending = reserve(3, DirectRole::Accepted);
    let listed: Vec<_> = table
        .accepted_sessions()
        .into_iter()
        .map(|(vmac, uuid, session)| (vmac, uuid, session.peer_address.port()))
        .collect();
    assert_eq!(listed, [([2; 6], [2; 16], 2)]);
}

#[tokio::test]
async fn each_established_peer_is_listed_once_and_never_more_than_the_limit() {
    let ca = TestCa::generate();
    let mut listener = start(&ca, 2).await;
    assert!(listener.sessions().is_empty());

    // Dialled out of order: the list is by VMAC.
    let (second, accepted) = connect(&listener, &ca, [0x02; 6], [2; 16]).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let first_tls = ca.node_config(vec!["node".into()]);
    let (first, accepted) = connect_with(&listener, first_tls.clone(), [0x01; 6], [1; 16]).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let sessions = listener.sessions();
    assert_eq!(vmacs(&listener), [[0x01; 6], [0x02; 6]]);
    assert_eq!(sessions[0].device_uuid, [1; 16]);
    assert_eq!(sessions[1].device_uuid, [2; 16]);
    for session in &sessions {
        assert_eq!(
            session.peer_address.ip(),
            "127.0.0.1".parse::<std::net::IpAddr>().unwrap()
        );
        assert_ne!(session.peer_address, listener.local_addr());
        assert_eq!(session.tls.side(), ScTlsSide::Accepted);
        // Both ends under the default policy settle on the hybrid.
        assert_eq!(
            session.tls.key_exchange(),
            Some(ScKeyExchangeGroup::X25519Mlkem768)
        );
        assert_eq!(session.tls.key_exchange_kind(), ScKeyExchangeKind::Hybrid);
        // The listener's own limit, and the scheme the dialling node signed
        // its full handshake with, as the listener's verifier accepted it
        // (#2902, #2904).
        assert_eq!(session.tls.peer_chain_limit().get(), CHAIN_LIMIT);
        assert_eq!(
            session.tls.peer_signature_scheme(),
            Some(ScSignatureScheme::EcdsaSecp256r1Sha256)
        );
    }

    // A third peer is over the limit: refused, and not listed.
    let (_third, refused) = connect(&listener, &ca, [0x03; 6], [3; 16]).await;
    assert_eq!(refused.function, ScFunction::Result);
    assert_eq!(vmacs(&listener), [[0x01; 6], [0x02; 6]]);

    // The same device again, with its certificate, replaces its entry:
    // still one for it.
    let before: SocketAddr = listener.sessions()[0].peer_address;
    let (_again, accepted) = connect_with(&listener, first_tls, [0x01; 6], [1; 16]).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    assert_eq!(vmacs(&listener), [[0x01; 6], [0x02; 6]]);
    assert_ne!(listener.sessions()[0].peer_address, before);
    drop(first);

    // A peer that goes is taken off; the stop takes the rest.
    drop(second);
    until("the closed peer is taken off", || {
        vmacs(&listener) == [[0x01; 6]]
    })
    .await;
    listener.stop().await;
    assert!(listener.sessions().is_empty());
}

/// A node's direct dial to a direct listener (#2902, #2904): each end's
/// session keeps its own peer chain limit, and the scheme the other end
/// signed its handshake with, as each end's verifier wrapper noted it.
#[tokio::test]
async fn a_direct_dial_records_each_ends_limit_and_the_peers_signature() {
    let ca = TestCa::generate();
    let mut listener = start(&ca, 2).await;
    let dialler = ca
        .node_config(vec!["node".into()])
        .with_peer_chain_limit(ScPeerChainLimit::new(3).unwrap())
        .unwrap();
    let (ws, accepted) = connect_with(&listener, dialler, [0x04; 6], [4; 16]).await;
    assert_eq!(accepted.function, ScFunction::ConnectAccept);
    let p256 = Some(ScSignatureScheme::EcdsaSecp256r1Sha256);

    let dialled = ws.peer_info().session();
    assert_eq!(dialled.side(), ScTlsSide::Dialled);
    assert_eq!(dialled.peer_chain_limit().get(), 3);
    assert_eq!(dialled.peer_signature_scheme(), p256);

    let sessions = listener.sessions();
    assert_eq!(sessions.len(), 1);
    let accepted = &sessions[0].tls;
    assert_eq!(accepted.side(), ScTlsSide::Accepted);
    assert_eq!(accepted.peer_chain_limit().get(), CHAIN_LIMIT);
    assert_eq!(accepted.peer_signature_scheme(), p256);
    drop(ws);
    listener.stop().await;
}
