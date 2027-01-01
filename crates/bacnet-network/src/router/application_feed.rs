//! The router's local deliveries, handed to the stack on its
//! [application port](super::RouterApplicationPort) (#1808).
//!
//! One task takes each APDU off the router's local queue and passes it up
//! as an NPDU whose SNET and SADR name its origin, with the network of the
//! port it came in on in its provenance. Everything goes to the
//! one stack on the port: which role takes an APDU is for a node's own
//! ingress to tell (#3191).
//!
//! The port holds a few NPDUs, and the task takes an APDU off the router's
//! queue only once the port has room for it, so the router's queue, with
//! its admission accounting and per-source quota, stays the buffer that
//! fills and drops. The router itself never waits.

use std::sync::Arc;

use bacnet_npdu::{Address, GLOBAL_NETWORK, NetworkPriority, Npdu};
use bacnet_transport::port::ReceivedNpdu;
use bytes::Bytes;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::debug;

use super::application_replies::Replies;
use super::options::sealed::ApduSource;
use crate::layer::ReceivedApdu;

/// The NPDUs the port holds for the stack above. Few: see the module docs.
pub(super) const QUEUE: usize = 4;

/// The router's local queue, until the port's start gives it to the task
/// that hands it up, and that task. Dropped, it lets go of the queue and
/// ends the task, and with it what the task sent to.
#[derive(Default)]
pub(super) struct Feed {
    source: Option<ApduSource>,
    task: Option<JoinHandle<()>>,
}

impl Feed {
    /// The feed from `source`, not started.
    pub(super) fn new(source: ApduSource) -> Self {
        Self {
            source: Some(source),
            task: None,
        }
    }

    /// Start handing up what the router delivers, each Confirmed-Request's
    /// reply plan kept in `replies`. The queue returned closes once the
    /// router's does.
    pub(super) fn start(&mut self, replies: Arc<Replies>) -> mpsc::Receiver<ReceivedNpdu> {
        let (up, stack) = mpsc::channel(QUEUE);
        self.task = self
            .source
            .take()
            .map(|source| tokio::spawn(run(source, up, replies)));
        stack
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

/// Take APDUs off `apdus` and hand them `up`, as the module docs say, until
/// either queue closes.
async fn run(mut apdus: ApduSource, up: mpsc::Sender<ReceivedNpdu>, replies: Arc<Replies>) {
    while let Ok(room) = up.reserve().await {
        let Some(apdu) = apdus.recv().await else {
            return;
        };
        if let Some(npdu) = deliver(apdu, &replies) {
            room.send(npdu);
        }
    }
}

/// `apdu` as the NPDU the stack gets: with its origin as SNET and SADR, and
/// a Confirmed-Request's reply plan kept in `replies`. Nothing, logged, when
/// it has no origin that can be written.
fn deliver(apdu: ReceivedApdu, replies: &Replies) -> Option<ReceivedNpdu> {
    let (network, mac) = match (&apdu.source_network, apdu.ingress_network) {
        (Some(source), _) => (source.network, source.mac_address.as_slice()),
        (None, Some(network)) => (network, apdu.source_mac.as_slice()),
        (None, None) => {
            debug!("router application: an APDU with no ingress network");
            return None;
        }
    };
    let npdu = Npdu {
        expecting_reply: false,
        priority: NetworkPriority::Normal,
        destination: apdu.global_broadcast.then_some(Address {
            network: GLOBAL_NETWORK,
            mac: &[],
        }),
        source: Some(Address { network, mac }),
        hop_count: 255,
        message_type: None,
        vendor_id: None,
        payload: &apdu.apdu,
        payload_offset: 0,
    };
    let mut buf = vec![0; npdu.encoded_len()];
    if let Err(error) = npdu.encode_into(&mut buf) {
        debug!(%error, "router application: an APDU with no writable source");
        return None;
    }
    if let Some(response) = apdu.router_response {
        replies.save(network, mac, &apdu.apdu, response);
    }
    Some(ReceivedNpdu {
        npdu: Bytes::from(buf),
        source_mac: apdu.source_mac,
        link_layer_group: apdu.is_group && !apdu.global_broadcast,
        data_attributes: apdu.data_attributes,
        // SNET names the sender's network, which can lie behind another
        // router; the port it came in on goes up beside it (#3379).
        provenance: apdu.provenance.with_ingress_network(apdu.ingress_network),
        // Answers go back through the saved plan, not on the arrival link's
        // reply paths.
        direct_response: None,
        reply_tx: None,
    })
}

#[cfg(test)]
#[path = "application_feed_tests.rs"]
mod tests;
