//! Opaque relay mechanics only. The caller owns explicit family admission.
use super::*;

pub(super) async fn relay(
    wire: &[u8],
    msg: &ScMessage,
    source: Vmac,
    target: HubRelayTarget,
    clients: &Clients,
    source_sink: &Arc<Mutex<WsSink>>,
    relay_send_budget: std::time::Duration,
) -> ResultRelayDisposition {
    let Some(frame) = encode_hub_relay_frame(wire, msg, source, target) else {
        return ResultRelayDisposition::Continue;
    };
    let frame = frame.freeze();
    let sinks: Vec<HubRelaySink> = {
        let map = clients.lock().await;
        if !registered_client_matches_sink_in_map(&map, source, source_sink) {
            return ResultRelayDisposition::CloseSource;
        }
        if let HubRelayTarget::Unicast(destination) = target
            && destination != source
            && !map.contains_key(&destination)
        {
            super::outcomes::increment(&clients.outcomes.unicast_no_target);
        }
        let capture = |vmac: Vmac, client: &HubClient| {
            // The body is opaque, not an NPDU. Only the final encoded BVLC
            // length applies, including the added broadcast origin address.
            if frame.len() > usize::from(client.max_bvlc) {
                if matches!(target, HubRelayTarget::Unicast(_)) {
                    super::outcomes::increment(&clients.outcomes.unicast_target_limit);
                }
                return None;
            }
            Some(HubRelaySink::capture(vmac, client))
        };
        // Never back to the source. A unicast is one lookup by its
        // destination, whatever the number of clients (#2919). The
        // self-unicast arm is not reached today: each of the four callers in
        // `handler.rs` (the unknown-function, advertisement, proprietary and
        // address-resolution arms) drops a unicast to its own sender before
        // calling. It stays so that a fifth caller cannot echo by omission.
        match target {
            HubRelayTarget::Unicast(destination) if destination == source => Vec::new(),
            HubRelayTarget::Unicast(destination) => map
                .get(&destination)
                .and_then(|client| capture(destination, client))
                .into_iter()
                .collect(),
            HubRelayTarget::Broadcast => map
                .iter()
                .filter(|(vmac, _)| **vmac != source)
                .filter_map(|(&vmac, client)| capture(vmac, client))
                .collect(),
        }
    };
    let sends = sinks.into_iter().map(|sink| {
        let frame = frame.clone();
        async move {
            if matches!(target, HubRelayTarget::Unicast(_)) {
                super::relay_send::unicast(
                    source,
                    &sink,
                    clients,
                    Message::Binary(frame),
                    relay_send_budget,
                    &super::relay_send::SocketIo,
                )
                .await;
                return;
            }
            let send = super::relay_send::send(
                &sink,
                clients,
                Message::Binary(frame),
                &super::relay_send::SocketIo,
            );
            // Each destination gets one bounded attempt, including sink lock
            // acquisition. Timeout does not retire, retry or roll back bytes
            // already buffered by the WebSocket; liveness remains independent.
            match tokio::time::timeout(relay_send_budget, send).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => {
                    crate::warn_throttled!(
                        clients.relay_warning,
                        "Hub: opaque relay failed to {:02x?}: {error}",
                        sink.vmac
                    );
                }
                Err(_) => {
                    crate::warn_throttled!(
                        clients.relay_warning,
                        "Hub: opaque relay timed out to {:02x?}",
                        sink.vmac
                    );
                }
            }
        }
    });
    futures_util::future::join_all(sends).await;
    ResultRelayDisposition::Continue
}
