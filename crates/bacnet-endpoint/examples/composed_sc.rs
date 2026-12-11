//! Endpoint SC example (validation + loopback composition, no hub I/O).
//!
//! Old path: `BACnetClient::sc_builder()...build().await` (dials a hub).
//! New path: `Node::builder(ScHubLink::new(hubs, vmac, uuid))`, whose build
//! dials (`sc-tls`), or `Node::builder(ScSocketLink::new(ws, vmac, uuid))`
//! over a socket the caller dialled (proven against the local
//! constrained-TLS hub in `rb16_sc_proof`). This example exercises the
//! loopback composition locally: validation + unstarted build, which is also
//! what unit proofs use. Real hub dial needs `sc-tls` + a running `ScHub`.
//!
//! Run with: `cargo run -p bacnet-endpoint --example composed_sc`
#![allow(clippy::print_stdout)] // an example demonstrates itself by printing

use std::time::Duration;

use bacnet_endpoint::Node;
use bacnet_endpoint::link::{LinkNode, LinkSpec, ScSocketLink};
use bacnet_transport::sc::LoopbackWebSocket;

/// A link over a loopback socket, whose hub end is dropped.
fn link(vmac: [u8; 6], uuid: [u8; 16]) -> ScSocketLink<LoopbackWebSocket> {
    let (ws_client, _ws_hub) = LoopbackWebSocket::pair();
    ScSocketLink::new(ws_client, vmac, uuid)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Validation without hub I/O: good config passes, reserved VMAC and
    // zero UUID fail fast with typed errors.
    let silent = LinkNode::silent;
    assert!(link([0x02; 6], [0x11; 16]).validate(silent()).is_ok());
    assert!(link([0; 6], [0x11; 16]).validate(silent()).is_err());
    assert!(link([0x02; 6], [0; 16]).validate(silent()).is_err());
    assert!(
        link([0x02; 6], [0x11; 16])
            .heartbeat(Duration::from_secs(1), Duration::from_secs(60))
            .validate(silent())
            .is_err()
    );
    println!("SC validation OK.");

    // Loopback composition: no TLS, no hub dial. The caller drives the hub
    // side for handshake in unit proofs; here we prove the typed node
    // builds with no leases and no policy outcomes yet.
    let session = Node::builder(link([0x02; 6], [0x22; 16]))
        .silent_client()
        .build()
        .await?;
    assert_eq!(session.active_leases(), 0);
    assert!(
        session.client().is_err(),
        "an unstarted session gives no client yet"
    );
    println!("SC loopback session builds OK (unstarted; hub dial is sc-tls).");

    // Identity agreement is checked at build (a mismatched UUID or VMAC
    // fails before any I/O). Documented here without a live hub; see
    // `rb16_sc_proof` for the exercised path.
    println!("done.");
    Ok(())
}
