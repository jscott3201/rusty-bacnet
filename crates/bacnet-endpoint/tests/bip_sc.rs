//! RB-15 concrete transport controls (no real-transport proofs).
//!
//! B/IP modes + SC builder validation live at endpoint level as concrete
//! types (not generic-trait erasure). Real one-socket B/IP + SC proofs are
//! RB-16/17 and stay out of scope.

use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bacnet_endpoint::{Node, read_only_server};
use bacnet_transport::bbmd::{BdtEntry, ForeignDevicePolicy};
use bacnet_transport::bip::{
    BbmdOptions, BipMode, BipTransport, FanoutPolicy, ForeignDeviceConfig,
};
use bacnet_transport::link::{BipLink, ScSocketLink};
use bacnet_transport::port::TransportPort;
use bacnet_transport::sc::LoopbackWebSocket;
use bacnet_types::bip_port::BipPortMode;

fn bdt_entry(ip: [u8; 4], port: u16) -> BdtEntry {
    BdtEntry {
        ip,
        port,
        broadcast_mask: [255, 255, 255, 255],
    }
}

fn foreign() -> BipMode {
    BipMode::Foreign(ForeignDeviceConfig {
        bbmd: (Ipv4Addr::LOCALHOST, 47808).into(),
        renewal_interval: None,
        ttl: 60,
    })
}

fn link() -> BipLink {
    BipLink::new(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST)
}

/// The mode of the B/IP transport `link` opens, unstarted, as a silent
/// client's build opens it.
async fn built_mode(link: BipLink) -> BipPortMode {
    let seen = Arc::new(Mutex::new(None));
    let into = Arc::clone(&seen);
    let node = Node::builder(link)
        .silent_client()
        .queue_capacity(8)
        .map_transport(move |transport: BipTransport| {
            *into.lock().unwrap() = transport.bip_port().map(|port| port.mode);
            transport
        })
        .build()
        .await
        .expect("B/IP node must build");
    drop(node);
    let mode = seen.lock().unwrap().take();
    mode.expect("a B/IP port")
}

#[tokio::test]
async fn bip_builder_applies_the_mode_concretely() {
    let bbmd = BipMode::Bbmd(BbmdOptions {
        bdt: vec![bdt_entry([127, 0, 0, 1], 47808)],
        foreign_device_policy: Some(ForeignDevicePolicy::default()),
        management_acl: vec![[127, 0, 0, 1]],
        fanout_policy: FanoutPolicy::default(),
        bdt_persist_path: None,
        alone_on_subnet: false,
        nat: None,
    });
    // The transport builds unstarted, in the mode given: a BBMD's tables
    // appear only once `start()` creates them.
    assert!(matches!(
        built_mode(link().mode(bbmd)).await,
        BipPortMode::Bbmd { tables: None }
    ));
    let BipPortMode::Foreign { registration } = built_mode(link().mode(foreign())).await else {
        panic!("foreign mode");
    };
    assert_eq!(registration.subscription_lifetime(), 60);
}

/// One mode at a time: a later `mode` replaces an earlier one, so a BBMD
/// that also registers as a foreign device can't be built (#938).
#[tokio::test]
async fn bip_builder_keeps_only_the_last_mode() {
    let link_mode = link()
        .mode(BipMode::Bbmd(BbmdOptions::default()))
        .mode(foreign());
    assert!(matches!(
        built_mode(link_mode).await,
        BipPortMode::Foreign { .. }
    ));
    let link_mode = link().mode(foreign()).mode(BipMode::Normal);
    assert!(matches!(built_mode(link_mode).await, BipPortMode::Normal));
}

/// (Before #2617 PR 5b a server-only session with no Device, which its
/// start refused; a node that serves has a Device now.)
#[tokio::test]
async fn bip_builder_builds_unstarted_session() {
    let session = Node::builder(link())
        .device(bacnet_endpoint::DeviceIdentity::new(1001, 42).unwrap())
        .server(read_only_server())
        .build()
        .await
        .expect("unstarted B/IP session must build");
    // Unstarted session owns no leases and no policy outcomes yet.
    assert_eq!(session.active_leases(), 0);
    // Only an SC session has an SC link (#1946).
    assert!(session.link().sc.is_none());
}

/// Whether a silent client on an SC link over a loopback socket builds:
/// the build checks the link's settings and connects to no hub.
async fn sc_builds(link: ScSocketLink<LoopbackWebSocket>) -> bool {
    Node::builder(link).silent_client().build().await.is_ok()
}

fn sc_link(vmac: [u8; 6], uuid: [u8; 16]) -> ScSocketLink<LoopbackWebSocket> {
    let (ws_client, _ws_hub) = LoopbackWebSocket::pair();
    ScSocketLink::new(ws_client, vmac, uuid)
}

#[tokio::test]
async fn sc_builder_validates_concrete_identity_without_hub_io() {
    assert!(sc_builds(sc_link([0x02; 6], [0x11; 16])).await);
    assert!(!sc_builds(sc_link([0; 6], [0x11; 16])).await, "zero VMAC");
    let broadcast = bacnet_transport::sc_frame::BROADCAST_VMAC;
    assert!(
        !sc_builds(sc_link(broadcast, [0x11; 16])).await,
        "broadcast VMAC"
    );
    assert!(!sc_builds(sc_link([0x02; 6], [0; 16])).await, "zero UUID");
}

#[tokio::test]
async fn sc_builder_validates_heartbeat_and_reconnect() {
    let good = || sc_link([0x02; 6], [0x11; 16]);
    let bad_interval = good().heartbeat(Duration::from_secs(1), Duration::from_secs(60));
    assert!(!sc_builds(bad_interval).await);

    let inverted = good().heartbeat(Duration::from_secs(30), Duration::from_secs(30));
    assert!(!sc_builds(inverted).await);

    let bad_reconnect = good().reconnect(bacnet_transport::sc::ScReconnectConfig {
        initial_delay_ms: 0,
        max_delay_ms: 1,
        max_retries: Some(3),
    });
    assert!(!sc_builds(bad_reconnect).await);
}

#[tokio::test]
async fn sc_loopback_builder_constructs_typed_session() {
    let (ws_client, _ws_hub) = LoopbackWebSocket::pair();
    let session = Node::builder(ScSocketLink::new(ws_client, [0x02; 6], [0x22; 16]))
        .silent_client()
        .build()
        .await
        .expect("typed SC loopback session must build");
    assert_eq!(session.active_leases(), 0);
    let status = session
        .link()
        .sc
        .as_ref()
        .expect("an SC link")
        .connection_status();
    assert_eq!(
        status.state,
        bacnet_transport::sc::ScConnectionState::Disconnected
    );
    assert_eq!(status.active_hub, None);
}
