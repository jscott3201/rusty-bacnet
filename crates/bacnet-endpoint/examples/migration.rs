//! Migration adapter example (docs-level, no facade code).
//!
//! Maps old standalone `BACnetClient` / `BACnetServer` builder calls to
//! [`Node::builder`] over each kind of link. This is documentation as
//! runnable code: each adapter builds an UNSTARTED node with the same
//! identity/database the standalone path would use. There is no facade,
//! no parts API, and no second hidden owner — the standalone types stay as
//! untouched compat surfaces.
//!
//! Run with: `cargo run -p bacnet-endpoint --example migration`
#![allow(clippy::print_stdout)] // an example demonstrates itself by printing

use std::net::Ipv4Addr;

use bacnet_endpoint::identity::{DeviceIdentity, build_database_with_extra};
use bacnet_endpoint::link::{BipLink, MstpLink, Prebuilt, ScSocketLink};
use bacnet_endpoint::{Node, read_only_server};
use bacnet_transport::bip::BipTransport;
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::mstp::{LoopbackSerial, MstpTransport};
use bacnet_transport::sc::{LoopbackWebSocket, ScTransport};

/// Old: `BACnetClient::bip_builder().interface(i).port(p).broadcast_address(b).build().await`
/// New: a silent client over the same addressing.
async fn migrate_bip_client(
    interface: Ipv4Addr,
    port: u16,
    broadcast: Ipv4Addr,
) -> Result<Node<BipTransport>, bacnet_types::error::Error> {
    // `?` turns a refused build into `Error`, its database let go of.
    Ok(Node::builder(BipLink::new(interface, port, broadcast))
        .silent_client()
        .build()
        .await?)
}

/// Old: `BACnetServer::bip_builder().database(db)...build().await`
/// New: a node with the identity-built database and the read-only server;
/// give `server` another builder for another policy.
async fn migrate_bip_server(
    interface: Ipv4Addr,
    port: u16,
    broadcast: Ipv4Addr,
    identity: DeviceIdentity,
) -> Result<Node<BipTransport>, bacnet_types::error::Error> {
    let db = build_database_with_extra(&identity, Vec::new())?;
    Ok(Node::builder(BipLink::new(interface, port, broadcast))
        .database(db)
        .device(identity)
        .server(read_only_server())
        .build()
        .await?)
}

/// Old: `BACnetClient::sc_builder()...build().await` (after hub dial).
/// New: [`ScSocketLink`] over the caller-dialed socket; loopback shown
/// here so the adapter runs without a hub.
async fn migrate_sc_loopback(
    vmac: [u8; 6],
    uuid: [u8; 16],
    ws: LoopbackWebSocket,
) -> Result<Node<ScTransport<LoopbackWebSocket>>, bacnet_types::error::Error> {
    Ok(Node::builder(ScSocketLink::new(ws, vmac, uuid))
        .silent_client()
        .build()
        .await?)
}

/// Old: `generic_builder().transport(MstpTransport::new(serial, ...))`.
/// New: [`MstpLink::new(serial, station)`](MstpLink::new) (serial taken
/// once).
async fn migrate_mstp<S: bacnet_transport::mstp::SerialPort>(
    serial: S,
    station: u8,
) -> Result<Node<MstpTransport<S>>, bacnet_types::error::Error> {
    Ok(Node::builder(MstpLink::new(serial, station))
        .silent_client()
        .build()
        .await?)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Standalone Loopback composition keeps working untouched; the node
    // equivalent owns the same transport shape above both roles. A node
    // with a Device serves it, here with the read-only server.
    let (transport, _peer) = LoopbackTransport::pair(vec![0x01], vec![0x02]);
    let mut standalone_shape = Node::builder(Prebuilt::new(transport))
        .device(DeviceIdentity::new(1002, 42)?)
        .server(read_only_server())
        .build()
        .await?;
    standalone_shape.start().await?;
    assert_eq!(standalone_shape.active_leases(), 0);
    standalone_shape.stop().await?;
    println!("loopback shape OK.");

    let client = migrate_bip_client(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST).await?;
    assert_eq!(client.active_leases(), 0);
    println!("migrate: BACnetClient::bip_builder -> Node::builder(BipLink).silent_client() OK.");

    let identity = DeviceIdentity::new(1001, 42)?.with_bip_port(1, 0, Ipv4Addr::LOCALHOST, 0)?;
    let server = migrate_bip_server(Ipv4Addr::LOCALHOST, 0, Ipv4Addr::BROADCAST, identity).await?;
    assert_eq!(server.active_leases(), 0);
    println!("migrate: BACnetServer::bip_builder -> Node::builder(BipLink).device(..) OK.");

    let (ws_client, _ws_hub) = LoopbackWebSocket::pair();
    let sc = migrate_sc_loopback([0x02; 6], [0x33; 16], ws_client).await?;
    assert_eq!(sc.active_leases(), 0);
    println!("migrate: sc_builder -> Node::builder(ScSocketLink) OK.");

    let (serial, _peer_serial) = LoopbackSerial::pair();
    let mstp = migrate_mstp(serial, 5).await?;
    assert_eq!(mstp.active_leases(), 0);
    println!("migrate: generic_builder(mstp) -> Node::builder(MstpLink) OK.");

    println!("done (adapters build unstarted nodes; caller drives start/stop).");
    Ok(())
}
