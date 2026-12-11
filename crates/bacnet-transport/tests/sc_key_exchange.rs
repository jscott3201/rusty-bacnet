//! The BACnet/SC key-exchange policy over real mutual TLS on loopback
//! (#2871): what each pair of policies settles on, what is refused and how
//! the refusal is typed, and that a station on the path cannot remove the
//! hybrid without breaking the handshake.
#![cfg(feature = "sc-tls")]

#[path = "support/sc_kx.rs"]
mod sc_kx;

use std::time::Duration;

use bacnet_test_support::wait_until;
use bacnet_transport::sc::{
    ScConnectError, ScDisconnectCause, ScKeyExchangeFailure, ScTlsFailure, WebSocketPort,
};
use bacnet_transport::sc_hub::ScHub;
use bacnet_transport::sc_tls::{
    DirectAcceptConfig, DirectListener, ScHandshakeKind, ScKeyExchangeGroup as Group,
    ScKeyExchangePolicy as Policy, TlsWebSocket,
};
use bacnet_types::enums::ErrorCode;
use bacnet_types::error::Error;
use rustls::{HandshakeKind, NamedGroup};
use sc_kx::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// The typed key-exchange failure a refused dial carries.
fn kx_failure(error: &Error) -> ScKeyExchangeFailure {
    let connect = ScConnectError::from_error(error).unwrap_or_else(|| panic!("untyped: {error}"));
    assert_eq!(
        ScDisconnectCause::from_error(error).error_code(),
        Some(ErrorCode::TLS_ERROR),
        "{error}"
    );
    match connect {
        ScConnectError::WebSocket {
            tls: Some(ScTlsFailure::KeyExchange(failure)),
            ..
        } => *failure,
        other => panic!("not a key-exchange failure: {other:?}"),
    }
}

/// The hub has let go of every connection that did not register.
async fn settled(hub: &ScHub, clients: usize) {
    wait_until("the hub settles", || async {
        let status = hub.status().await;
        status.handshake_count == 0 && status.client_count == clients
    })
    .await;
}

async fn refusals(hub: &ScHub) -> u64 {
    hub.status().await.outcomes.key_exchange_refusals
}

#[tokio::test]
async fn two_of_our_peers_settle_on_the_hybrid_and_a_second_dial_resumes_on_it() {
    let site = Site::new();
    for policy in [Policy::PreferHybrid, Policy::HybridRequired] {
        let hub = start_hub(site.hub_under(policy)).await;
        assert_eq!(hub.status().await.key_exchange_policy, policy);
        let node = site.node_under(policy);
        let first = dial(hub.local_addr().unwrap(), node.clone()).await.unwrap();
        assert_eq!(group(&first), Group::X25519Mlkem768, "{policy}");
        assert_eq!(first.link_tls().unwrap().key_exchange_policy(), policy);
        assert_eq!(first.peer_info().handshake_kind(), ScHandshakeKind::Full);
        // Every resumed TLS 1.3 handshake runs a new exchange from the
        // policy's list, so a resumption is hybrid too.
        let second = dial(hub.local_addr().unwrap(), node).await.unwrap();
        assert_eq!(
            second.peer_info().handshake_kind(),
            ScHandshakeKind::Resumed
        );
        assert_eq!(group(&second), Group::X25519Mlkem768, "{policy}");
        assert_eq!(refusals(&hub).await, 0);
    }
}

#[tokio::test]
async fn mixed_policies_settle_on_the_best_group_both_permit() {
    let site = Site::new();
    for (hub_policy, node_policy, expected) in [
        (Policy::PreferHybrid, Policy::ClassicalOnly, Group::X25519),
        (Policy::ClassicalOnly, Policy::PreferHybrid, Group::X25519),
        (Policy::ClassicalOnly, Policy::ClassicalOnly, Group::X25519),
        (
            Policy::HybridRequired,
            Policy::PreferHybrid,
            Group::X25519Mlkem768,
        ),
        (
            Policy::PreferHybrid,
            Policy::HybridRequired,
            Group::X25519Mlkem768,
        ),
    ] {
        let hub = start_hub(site.hub_under(hub_policy)).await;
        let ws = dial(hub.local_addr().unwrap(), site.node_under(node_policy))
            .await
            .unwrap();
        assert_eq!(group(&ws), expected, "hub {hub_policy}, node {node_policy}");
        assert!(node_policy.permits(group(&ws)) && hub_policy.permits(group(&ws)));
    }
}

#[tokio::test]
async fn policies_with_no_group_in_common_refuse_with_the_dialers_policy_named() {
    let site = Site::new();
    for (hub_policy, node_policy) in [
        (Policy::HybridRequired, Policy::ClassicalOnly),
        (Policy::ClassicalOnly, Policy::HybridRequired),
    ] {
        let hub = start_hub(site.hub_under(hub_policy)).await;
        let error = dial(hub.local_addr().unwrap(), site.node_under(node_policy))
            .await
            .err()
            .expect("no group in common");
        let failure = kx_failure(&error);
        assert!(
            matches!(failure, ScKeyExchangeFailure::RefusedOffer { policy, .. } if policy == node_policy),
            "{failure:?}"
        );
        assert_eq!(failure.policy(), node_policy);
        // The text names the policy in force and no other.
        let text = error.to_string();
        assert!(text.contains(node_policy.as_str()), "{text}");
        for other in Policy::ALL.iter().copied() {
            assert!(
                other == node_policy || !text.contains(other.as_str()),
                "{text}"
            );
        }
        settled(&hub, 0).await;
        assert_eq!(refusals(&hub).await, 1, "hub {hub_policy}");
    }
}

#[tokio::test]
async fn a_secp256r1_only_server_is_reached_under_prefer_and_refused_under_required() {
    let site = Site::new();
    let mut server = serve_raw(site.raw_server(vec![kx::SECP256R1])).await;

    // Prefer: one HelloRetryRequest, then secp256r1, as before this change.
    let ws = dial(server.addr, site.node()).await.unwrap();
    assert_eq!(group(&ws), Group::Secp256r1);
    assert!(matches!(
        server.next().await,
        Seen::Tls(
            NamedGroup::secp256r1,
            HandshakeKind::FullWithHelloRetryRequest
        )
    ));
    assert!(matches!(server.next().await, Seen::Upgraded));

    // Required: a typed refusal, and the dial stops at TLS.
    let error = dial(server.addr, site.node_under(Policy::HybridRequired))
        .await
        .err()
        .expect("the server has no hybrid group");
    let failure = kx_failure(&error);
    assert!(
        matches!(
            failure,
            ScKeyExchangeFailure::RefusedOffer {
                policy: Policy::HybridRequired,
                ..
            }
        ),
        "{failure:?}"
    );
    let seen = server.next().await;
    assert!(matches!(seen, Seen::TlsFailed(_)), "{seen:?}");

    // Classical only: secp256r1 after a retry (the first share is x25519).
    let ws = dial(server.addr, site.node_under(Policy::ClassicalOnly))
        .await
        .unwrap();
    assert_eq!(group(&ws), Group::Secp256r1);
}

#[tokio::test]
async fn a_classical_only_node_is_refused_by_a_hybrid_only_server() {
    let site = Site::new();
    let mut server = serve_raw(site.raw_server(vec![kx::X25519MLKEM768])).await;
    let error = dial(server.addr, site.node_under(Policy::ClassicalOnly))
        .await
        .err()
        .expect("the node offers no hybrid group");
    assert_eq!(kx_failure(&error).policy(), Policy::ClassicalOnly);
    assert!(matches!(server.next().await, Seen::TlsFailed(_)));
}

#[tokio::test]
async fn a_secp256r1_only_client_registers_under_prefer_and_is_refused_under_required() {
    let site = Site::new();
    let client = site.raw_client(vec![kx::SECP256R1]);

    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    let tls = raw_dial(addr, client.clone()).await.unwrap();
    assert_eq!(
        raw_outcome(&tls),
        (NamedGroup::secp256r1, HandshakeKind::Full)
    );
    upgrade(tls, addr)
        .await
        .expect("the hub goes on to WebSocket");
    assert_eq!(refusals(&hub).await, 0);

    let hub = start_hub(site.hub_under(Policy::HybridRequired)).await;
    let addr = hub.local_addr().unwrap();
    let error = raw_dial(addr, client).await.expect_err("refused in TLS");
    assert!(error.to_string().contains("HandshakeFailure"), "{error}");
    settled(&hub, 0).await;
    assert_eq!(refusals(&hub).await, 1);

    // A failure that is not about groups is not counted as one: a client
    // with no certificate, offering the hybrid.
    let anonymous = rustls::ClientConfig::builder_with_provider(provider(vec![kx::X25519MLKEM768]))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(site.roots())
        .with_no_client_auth();
    if let Ok(tls) = raw_dial(addr, anonymous.into()).await {
        assert!(upgrade(tls, addr).await.is_err());
    }
    settled(&hub, 0).await;
    assert_eq!(refusals(&hub).await, 1);
}

/// The hub's choice under prefer-hybrid: a client that names a hybrid ends
/// on one wherever it sits in the client's order (a rustls server alone
/// follows the client's order); a client with none is served classically.
#[tokio::test]
async fn the_hub_picks_the_hybrid_whenever_the_client_names_one() {
    let site = Site::new();
    // A client per row: rustls leads with the group the last server chose.
    let x25519_first = || site.raw_client(vec![kx::X25519, kx::X25519MLKEM768]);
    let no_hybrid = || site.raw_client(vec![kx::X25519, kx::SECP256R1]);
    use HandshakeKind::{Full, FullWithHelloRetryRequest as Retried};
    for (policy, client, expected) in [
        // The client sent only an x25519 share, so one retry.
        (
            Policy::PreferHybrid,
            x25519_first(),
            (NamedGroup::X25519MLKEM768, Retried),
        ),
        (
            Policy::PreferHybrid,
            no_hybrid(),
            (NamedGroup::X25519, Full),
        ),
        (
            Policy::HybridRequired,
            x25519_first(),
            (NamedGroup::X25519MLKEM768, Retried),
        ),
        (
            Policy::ClassicalOnly,
            x25519_first(),
            (NamedGroup::X25519, Full),
        ),
    ] {
        let hub = start_hub(site.hub_under(policy)).await;
        let addr = hub.local_addr().unwrap();
        let tls = raw_dial(addr, client).await.unwrap();
        assert_eq!(raw_outcome(&tls), expected, "{policy}");
        upgrade(tls, addr).await.unwrap();
        assert_eq!(refusals(&hub).await, 0);
    }
}

/// The hybrid-only configuration verifies clients as the main one does: a
/// client whose certificate another CA issued is refused through either,
/// and not as a key-exchange refusal.
#[tokio::test]
async fn an_untrusted_client_is_refused_through_either_hub_configuration() {
    let site = Site::new();
    let hub = start_hub(site.hub()).await;
    let addr = hub.local_addr().unwrap();
    for (offer, through) in [
        (vec![kx::X25519MLKEM768], "the hybrid-only configuration"),
        (vec![kx::X25519], "the main configuration"),
    ] {
        let stranger = Site::new().identity();
        let client = site.raw_clients_as(stranger, vec![offer]).remove(0);
        // A TLS 1.3 client finishes before the server has judged its
        // certificate; the refusal shows on the first read after.
        match raw_dial(addr, client).await {
            Err(_) => {}
            Ok(tls) => {
                let error = upgrade(tls, addr).await.expect_err(through);
                // The hub's alert for a chain its CA did not sign (the two
                // test CAs share a name, so the signature check fails).
                assert!(
                    error.to_string().contains("received fatal alert"),
                    "{through}: {error}"
                );
            }
        }
        settled(&hub, 0).await;
        assert_eq!(refusals(&hub).await, 0, "{through}");
    }
    // A trusted client offering the same is served.
    let tls = raw_dial(addr, site.raw_client(vec![kx::X25519MLKEM768]))
        .await
        .unwrap();
    upgrade(tls, addr).await.unwrap();
}

/// The hub's two configurations share one session store: a session made
/// through one resumes through the other, with that connection's own group.
#[tokio::test]
async fn a_session_made_through_one_hub_configuration_resumes_through_the_other() {
    let site = Site::new();
    let hybrid: Groups = vec![kx::X25519MLKEM768, kx::X25519];
    let classical: Groups = vec![kx::X25519, kx::SECP256R1];
    for (first, second, groups) in [
        (
            hybrid.clone(),
            classical.clone(),
            (NamedGroup::X25519MLKEM768, NamedGroup::X25519),
        ),
        (
            classical,
            hybrid,
            (NamedGroup::X25519, NamedGroup::X25519MLKEM768),
        ),
    ] {
        let hub = start_hub(site.hub()).await;
        let addr = hub.local_addr().unwrap();
        let clients = site.raw_clients(vec![first, second]);
        let tls = raw_dial(addr, clients[0].clone()).await.unwrap();
        assert_eq!(raw_outcome(&tls), (groups.0, HandshakeKind::Full));
        // The upgrade reads, which takes in the session tickets.
        let _held = upgrade(tls, addr).await.unwrap();
        let tls = raw_dial(addr, clients[1].clone()).await.unwrap();
        assert_eq!(raw_outcome(&tls), (groups.1, HandshakeKind::Resumed));
        upgrade(tls, addr).await.unwrap();
    }
}

fn strip_first_hybrid(record: &[u8]) -> Vec<u8> {
    strip_client_hello(record, &[4588], &[4588])
}
fn strip_both_hybrids(record: &[u8]) -> Vec<u8> {
    strip_client_hello(record, &[4588, 4587], &[4588])
}
fn strip_hybrids_and_force_a_retry(record: &[u8]) -> Vec<u8> {
    strip_client_hello(record, &[4588, 4587], &[4588, 29])
}
fn strip_nothing(record: &[u8]) -> Vec<u8> {
    strip_client_hello(record, &[], &[])
}

/// A station on the path that removes the hybrid from the ClientHello does
/// not get a classical connection: both ends hash the ClientHello they saw
/// into the handshake keys, so the handshake fails. Nothing here falls back,
/// under the default policy or the strict one.
#[tokio::test]
async fn stripping_the_hybrid_from_the_client_hello_breaks_the_handshake() {
    let site = Site::new();
    for policy in [Policy::PreferHybrid, Policy::HybridRequired] {
        let hub = start_hub(site.hub_under(policy)).await;
        let upstream = hub.local_addr().unwrap();

        // The relay itself is transparent: an untouched record connects.
        let (relay, mut changed) = tampering_relay(upstream, strip_nothing).await;
        let ws = dial(relay, site.node_under(policy)).await.unwrap();
        assert_eq!(group(&ws), Group::X25519Mlkem768);
        assert!(!bounded(changed.recv()).await.unwrap());
        drop(ws);
        settled(&hub, 0).await;

        let rewrites: [Rewrite; 3] = [
            strip_first_hybrid,
            strip_both_hybrids,
            strip_hybrids_and_force_a_retry,
        ];
        for (index, rewrite) in rewrites.into_iter().enumerate() {
            // A new node each time, so no earlier session is offered.
            let (relay, mut changed) = tampering_relay(upstream, rewrite).await;
            let error = dial(relay, site.node_under(policy))
                .await
                .err()
                .unwrap_or_else(|| panic!("{policy}: rewrite {index} connected"));
            assert!(bounded(changed.recv()).await.unwrap(), "rewrite {index}");
            // A TLS failure: the dial finished no handshake.
            let connect = ScConnectError::from_error(&error).expect("typed");
            assert!(
                matches!(connect, ScConnectError::WebSocket { tls: Some(_), .. }),
                "{policy}: rewrite {index}: {connect:?}"
            );
            settled(&hub, 0).await;
        }
    }
}

/// rustls leads the next ClientHello with the group a server chose last
/// time, and since 0.23.46 remembers it only once that server is
/// authenticated. A server the node does not trust that picks x25519 must
/// not change what the next dial leads with.
#[tokio::test]
async fn an_unauthenticated_servers_choice_does_not_steer_the_next_dial() {
    let site = Site::new();
    let node = site.node();
    let mut stranger = serve_raw(Site::new().raw_server(vec![kx::X25519])).await;
    let error = dial(stranger.addr, node.clone())
        .await
        .err()
        .expect("untrusted");
    assert!(
        !matches!(
            ScConnectError::from_error(&error),
            Some(ScConnectError::WebSocket {
                tls: Some(ScTlsFailure::KeyExchange(_)),
                ..
            })
        ),
        "{error}"
    );
    let _ = stranger.next().await;

    // Same server name (127.0.0.1), a server with both groups: the node
    // still leads with the hybrid share, so no retry.
    let mut both = serve_raw(site.raw_server(vec![kx::X25519, kx::X25519MLKEM768])).await;
    let ws = dial(both.addr, node).await.unwrap();
    assert_eq!(group(&ws), Group::X25519Mlkem768);
    assert!(matches!(
        both.next().await,
        Seen::Tls(NamedGroup::X25519MLKEM768, HandshakeKind::Full)
    ));
}

/// The hub reads the ClientHello before it picks a configuration; the TLS
/// deadline and the handshake slot cover that read.
#[tokio::test]
async fn a_client_that_sends_no_or_half_a_client_hello_is_cut_at_the_tls_deadline() {
    let site = Site::new();
    let hub = start_hub_with_tls_timeout(site.hub(), Duration::from_millis(400)).await;
    let addr = hub.local_addr().unwrap();
    // A real first flight, to send half of.
    let name = rustls::pki_types::ServerName::try_from("127.0.0.1").unwrap();
    let mut hello = Vec::new();
    rustls::ClientConnection::new(site.raw_client(vec![kx::X25519MLKEM768]), name)
        .unwrap()
        .write_tls(&mut hello)
        .unwrap();
    for sent in [&hello[..0], &hello[..hello.len() / 2]] {
        let started = std::time::Instant::now();
        let mut tcp = bounded(TcpStream::connect(addr)).await.unwrap();
        tcp.write_all(sent).await.unwrap();
        wait_until("the slot is held", || async {
            hub.status().await.handshake_count == 1
        })
        .await;
        // The hub ends it; this side never closes.
        let mut rest = Vec::new();
        let _ = bounded(tcp.read_to_end(&mut rest)).await;
        assert!(started.elapsed() >= Duration::from_millis(350), "cut early");
        settled(&hub, 0).await;
    }
    assert_eq!(refusals(&hub).await, 0);
    // The hub still serves.
    let ws = dial(addr, site.node()).await.unwrap();
    assert_eq!(group(&ws), Group::X25519Mlkem768);
}

async fn direct_listener(site: &Site, policy: Policy) -> DirectListener {
    let config = DirectAcceptConfig::new(
        "127.0.0.1:0".parse().unwrap(),
        [0x21; 6],
        [0x21; 16],
        site.node_under(policy),
    );
    bounded(DirectListener::start(config)).await.unwrap().0
}

async fn dial_direct(
    listener: &DirectListener,
    tls: bacnet_transport::sc_tls::ScNodeTlsConfig,
) -> Result<TlsWebSocket, Error> {
    bounded(TlsWebSocket::connect_direct(
        &url(listener.local_addr()),
        tls,
    ))
    .await
}

#[tokio::test]
async fn direct_connections_follow_both_nodes_policies() {
    let site = Site::new();
    for (accept, dialer, expected) in [
        (
            Policy::PreferHybrid,
            Policy::PreferHybrid,
            Some(Group::X25519Mlkem768),
        ),
        (
            Policy::PreferHybrid,
            Policy::ClassicalOnly,
            Some(Group::X25519),
        ),
        (
            Policy::ClassicalOnly,
            Policy::PreferHybrid,
            Some(Group::X25519),
        ),
        (
            Policy::HybridRequired,
            Policy::PreferHybrid,
            Some(Group::X25519Mlkem768),
        ),
        (
            Policy::HybridRequired,
            Policy::HybridRequired,
            Some(Group::X25519Mlkem768),
        ),
        (Policy::HybridRequired, Policy::ClassicalOnly, None),
        (Policy::ClassicalOnly, Policy::HybridRequired, None),
    ] {
        let mut listener = direct_listener(&site, accept).await;
        let outcome = dial_direct(&listener, site.node_under(dialer)).await;
        match (expected, outcome) {
            (Some(expected), Ok(ws)) => assert_eq!(group(&ws), expected, "{accept} / {dialer}"),
            (None, Err(error)) => assert_eq!(kx_failure(&error).policy(), dialer),
            (expected, outcome) => panic!(
                "{accept} / {dialer}: expected {expected:?}, got {:?}",
                outcome.map(|ws| group(&ws))
            ),
        }
        listener.stop().await;
    }
}

/// The direct listener chooses as a hub does (#2887): under prefer-hybrid a
/// client that names a hybrid ends on one wherever it lists it (a rustls
/// server alone follows the client's order); a client with none is served
/// classically under prefer-hybrid and refused under hybrid-required.
#[tokio::test]
async fn the_direct_listener_picks_the_hybrid_whenever_the_client_names_one() {
    let site = Site::new();
    // A client per row: rustls leads with the group the last server chose.
    let x25519_first = || site.raw_client(vec![kx::X25519, kx::X25519MLKEM768]);
    let no_hybrid = || site.raw_client(vec![kx::X25519, kx::SECP256R1]);
    let secp256r1_only = || site.raw_client(vec![kx::SECP256R1]);
    use HandshakeKind::{Full, FullWithHelloRetryRequest as Retried};
    for (policy, client, expected) in [
        // The client sent only an x25519 share, so one retry.
        (
            Policy::PreferHybrid,
            x25519_first(),
            Some((NamedGroup::X25519MLKEM768, Retried)),
        ),
        (
            Policy::PreferHybrid,
            no_hybrid(),
            Some((NamedGroup::X25519, Full)),
        ),
        (
            Policy::PreferHybrid,
            secp256r1_only(),
            Some((NamedGroup::secp256r1, Full)),
        ),
        (
            Policy::HybridRequired,
            x25519_first(),
            Some((NamedGroup::X25519MLKEM768, Retried)),
        ),
        (Policy::HybridRequired, no_hybrid(), None),
        (
            Policy::ClassicalOnly,
            x25519_first(),
            Some((NamedGroup::X25519, Full)),
        ),
    ] {
        let mut listener = direct_listener(&site, policy).await;
        let outcome = raw_dial(listener.local_addr(), client).await;
        assert_eq!(outcome.as_ref().ok().map(raw_outcome), expected, "{policy}");
        listener.stop().await;
    }
}

/// Connect time, classical against hybrid: `cargo nextest run -p
/// bacnet-transport --features sc-tls --run-ignored only connect_time
/// --no-capture`. New nodes each time, so every handshake is a full one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "a measurement, not a check"]
async fn connect_time_classical_against_hybrid() {
    const DIALS: u32 = 200;
    let site = Site::new();
    for policy in [
        Policy::ClassicalOnly,
        Policy::PreferHybrid,
        Policy::ClassicalOnly,
        Policy::PreferHybrid,
    ] {
        let hub = start_hub(site.hub_under(policy)).await;
        let addr = hub.local_addr().unwrap();
        let nodes: Vec<_> = (0..DIALS).map(|_| site.node_under(policy)).collect();
        let started = std::time::Instant::now();
        for node in nodes {
            drop(dial(addr, node).await.unwrap());
        }
        let each = started.elapsed() / DIALS;
        println!("connect time, {policy}: {each:?} per full handshake and upgrade ({DIALS} dials)");
    }
}
