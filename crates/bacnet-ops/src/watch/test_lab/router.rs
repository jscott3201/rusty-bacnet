//! A router between the client's link and the lab device ([`Place`]).

use bacnet_encoding::npdu::{NpduAddress, decode_npdu, encode_npdu};
use bacnet_transport::loopback::LoopbackTransport;
use bacnet_transport::port::{ReceivedNpdu, TransportPort};
use bacnet_types::MacAddr;
use bytes::BytesMut;

use super::NETWORK;

/// The lab device's MAC, on the client's network its own or the router's.
const DEVICE: [u8; 1] = [2];

/// `npdu` as the router passes it on: from the device, or to it.
fn passed(npdu: ReceivedNpdu, from_device: bool) -> Option<BytesMut> {
    let mut npdu = decode_npdu(npdu.npdu).ok()?;
    if from_device {
        npdu.source = Some(NpduAddress {
            network: NETWORK,
            mac_address: MacAddr::from_slice(&DEVICE),
        });
    } else {
        let to = npdu.destination.take()?;
        if to.network != NETWORK || to.mac_address[..] != DEVICE {
            return None;
        }
    }
    let mut passed = BytesMut::new();
    encode_npdu(&mut passed, &npdu).unwrap();
    Some(passed)
}

/// Pass everything on between `near`, the router's port on the client's
/// network, and `far`, the one on the device's, until both are closed.
pub(super) async fn run(mut near: LoopbackTransport, mut far: LoopbackTransport) {
    let mut from_client = near.start().await.unwrap();
    let mut from_device = far.start().await.unwrap();
    loop {
        // A link that is closed takes no more: that is its end's to see.
        tokio::select! {
            Some(npdu) = from_client.recv() => {
                if let Some(npdu) = passed(npdu, false) {
                    let _ = far.send_unicast(&npdu, &DEVICE).await;
                }
            }
            Some(npdu) = from_device.recv() => {
                if let Some(npdu) = passed(npdu, true) {
                    let _ = near.send_unicast(&npdu, &[1]).await;
                }
            }
            else => return,
        }
    }
}
