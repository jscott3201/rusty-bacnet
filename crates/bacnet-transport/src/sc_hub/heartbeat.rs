//! Ownership of the existing hub-originated liveness probe (a local extension,
//! not a substitute for the initiating node's Annex AB.6.3 keepalive duty).
//!
//! Wire ACK matching is only 16 bits (AB.2.14–15). Local generations protect
//! asynchronous work, not a delayed wire ACK after reuse of the same message ID.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};

use bytes::{Bytes, BytesMut};
use futures_util::SinkExt;
use tokio::sync::{Mutex, Notify};
use tokio_tungstenite::tungstenite::{Error, Message};
use tracing::warn;

use super::ScHubProbePolicy;
use super::timing::HubTiming;
use super::{Clients, HubClient, Vmac, WsSink};
use crate::sc_frame::{ScFunction, ScMessage, encode_sc_message};

// Private I/O boundary: tests use the real TLS/WebSocket send, but control when
// its completion becomes visible to the sweep and supply the monotonic millisecond value.
pub(super) trait HeartbeatIo: Sync {
    fn now_ms(&self) -> u64;
    fn policy(&self) -> ScHubProbePolicy;
    fn send(
        &self,
        sink: &mut WsSink,
        frame: Message,
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

pub(super) struct SocketIo(pub HubTiming);

impl HeartbeatIo for SocketIo {
    fn policy(&self) -> ScHubProbePolicy {
        self.0.policy
    }
    fn now_ms(&self) -> u64 {
        self.0.now_ms()
    }

    async fn send(&self, sink: &mut WsSink, frame: Message) -> Result<(), Error> {
        sink.send(frame).await
    }
}

pub(super) async fn sweep(clients: &Clients, next_msg_id: &AtomicU16, io: &impl HeartbeatIo) {
    let (timed_out, idle): (Vec<_>, Vec<_>) = snapshot(clients, io.now_ms(), io.policy())
        .await
        .into_iter()
        .partition(|(_, decision)| *decision == HubHeartbeatSweepDecision::RemoveTimedOut);
    // Retire expired clients before potentially waiting on an idle client's sink.
    // Consume their tokens here: do not retain expired sockets during later sends.
    for (attempt, _) in timed_out {
        retire(clients, &attempt, Retirement::AckTimeout, io).await;
    }
    for (candidate, _) in idle {
        send_request(clients, &candidate, next_msg_id, io).await;
    }
}

#[derive(Clone)]
pub(super) struct Attempt {
    pub(super) vmac: Vmac,
    pub(super) sink: Arc<Mutex<WsSink>>,
    pub(super) generation: u64,
}

impl Attempt {
    fn matches(&self, client: &HubClient) -> bool {
        Arc::ptr_eq(&self.sink, &client.sink) && self.generation == client.heartbeat.generation
    }
}

pub(super) async fn snapshot(
    clients: &Clients,
    now: u64,
    policy: ScHubProbePolicy,
) -> Vec<(Attempt, HubHeartbeatSweepDecision)> {
    clients
        .lock()
        .await
        .iter()
        .filter_map(|(vmac, client)| {
            if client.closed.load(Ordering::Acquire) {
                return None;
            }
            let decision = decision(client, now, policy);
            (decision != HubHeartbeatSweepDecision::Keep).then(|| {
                (
                    Attempt {
                        vmac: *vmac,
                        sink: client.sink.clone(),
                        generation: client.heartbeat.generation,
                    },
                    decision,
                )
            })
        })
        .collect()
}

fn decision(client: &HubClient, now: u64, policy: ScHubProbePolicy) -> HubHeartbeatSweepDecision {
    hub_heartbeat_sweep_decision(
        now,
        client.last_activity.load(Ordering::Acquire),
        client.heartbeat.pending,
        policy.idle_age().as_millis() as u64,
        policy.ack_age().as_millis() as u64,
        policy.liveness_bound().as_millis() as u64,
    )
}

pub(super) async fn reserve(
    clients: &Clients,
    candidate: &Attempt,
    message_id: u16,
    io: &impl HeartbeatIo,
) -> Option<Attempt> {
    let mut map = clients.lock().await;
    let now = io.now_ms(); // fresh per attempt, not the earlier sweep snapshot
    let client = map.get_mut(&candidate.vmac).filter(|client| {
        Arc::ptr_eq(&client.sink, &candidate.sink)
            && !client.closed.load(Ordering::Acquire)
            && decision(client, now, io.policy()) == HubHeartbeatSweepDecision::SendRequest
    })?;
    let mut attempt = Attempt {
        vmac: candidate.vmac,
        sink: client.sink.clone(),
        generation: client.heartbeat.generation,
    };
    let Some(generation) = client.heartbeat.generation.checked_add(1) else {
        // Never recycle a local generation within this registration.
        let notify = retire_locked(
            &mut map,
            &clients.outcomes,
            &attempt,
            Retirement::GenerationExhausted,
            now,
            io.policy(),
        );
        drop(map);
        if let Some(notify) = notify {
            super::retirement::wake(&notify);
            warn!(vmac = ?attempt.vmac, "Hub: heartbeat generation exhausted, removing client");
        }
        return None;
    };
    client.heartbeat = HubHeartbeat {
        generation,
        pending: Some(PendingHeartbeat {
            message_id,
            published_at: now,
        }),
    };
    attempt.generation = generation;
    Some(attempt)
}

pub(super) async fn send_request(
    clients: &Clients,
    candidate: &Attempt,
    next_msg_id: &AtomicU16,
    io: &impl HeartbeatIo,
) {
    let message_id = next_msg_id.fetch_add(1, Ordering::Relaxed); // wire IDs wrap, including zero
    let hb = ScMessage {
        function: ScFunction::HeartbeatRequest,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::new(),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &hb);
    let frame = Message::Binary(buf.freeze());
    // Encode first; publish atomically before any externally observable send.
    let Some(attempt) = reserve(clients, candidate, message_id, io).await else {
        return;
    };
    let result = tokio::time::timeout(io.policy().send_budget(), async {
        let mut sink = attempt.sink.lock().await;
        // Only sink -> Clients nesting is permitted. Never hold Clients while
        // waiting for a sink or doing I/O. Revalidate after the sink wait.
        let current = {
            let map = clients.lock().await;
            map.get(&attempt.vmac).is_some_and(|client| {
                attempt.matches(client)
                    && client.heartbeat.pending.is_some()
                    && !client.closed.load(Ordering::Acquire)
            })
        };
        if !current {
            return Ok(());
        }
        // Replacement can still happen after this check. Old-sink work must
        // not mutate its replacement; this is not a no-more-bytes guarantee.
        io.send(&mut sink, frame).await
    })
    .await;
    if let Err(_) | Ok(Err(_)) = result {
        retire(clients, &attempt, Retirement::SendFailed, io).await;
    }
    // Success deliberately does nothing: an immediate ACK may already have
    // cleared pending, or another sweep may already have retired this attempt.
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Retirement {
    SendFailed,
    AckTimeout,
    GenerationExhausted,
}

pub(super) async fn retire(
    clients: &Clients,
    attempt: &Attempt,
    reason: Retirement,
    io: &impl HeartbeatIo,
) -> bool {
    let notify = {
        let mut map = clients.lock().await;
        retire_locked(
            &mut map,
            &clients.outcomes,
            attempt,
            reason,
            io.now_ms(),
            io.policy(),
        )
    };
    if let Some(notify) = notify {
        // Wake the owning dispatch and every sender targeting this identity.
        // The closed predicate also covers subscribers arriving after retirement.
        super::retirement::wake(&notify);
        warn!(vmac = ?attempt.vmac, ?reason, "Hub: retiring heartbeat client");
        true
    } else {
        false
    }
}

fn retire_locked(
    map: &mut HashMap<Vmac, HubClient>,
    outcomes: &super::outcomes::OutcomeCounters,
    attempt: &Attempt,
    reason: Retirement,
    now: u64,
    policy: ScHubProbePolicy,
) -> Option<Arc<Notify>> {
    let client = map
        .get(&attempt.vmac)
        .filter(|client| attempt.matches(client))?;
    if matches!(reason, Retirement::AckTimeout) {
        // A stale timeout snapshot must lose if ACK or a newer attempt won the map.
        if decision(client, now, policy) != HubHeartbeatSweepDecision::RemoveTimedOut {
            return None;
        }
    }
    let mut client = map.remove(&attempt.vmac)?;
    if let Some(record) = &mut client.record {
        use super::port_records as port;
        record.fail(match reason {
            Retirement::AckTimeout => port::HEARTBEAT_TIMEOUT,
            Retirement::SendFailed => port::HEARTBEAT_SEND_FAILED,
            Retirement::GenerationExhausted => port::HEARTBEAT_EXHAUSTED,
        });
    }
    super::outcomes::increment(&outcomes.heartbeat_retirements);
    client.heartbeat.pending = None;
    client.closed.store(true, Ordering::Release);
    Some(client.close_notify)
}

// Both fields are owned by the Clients mutex. ACK retains generation so late
// local completion cannot confuse an ACKed newer attempt with an older one.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct HubHeartbeat {
    pub(super) generation: u64,
    pub(super) pending: Option<PendingHeartbeat>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PendingHeartbeat {
    pub(super) message_id: u16,
    pub(super) published_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HubHeartbeatSweepDecision {
    Keep,
    SendRequest,
    RemoveTimedOut,
}

pub(super) fn hub_heartbeat_sweep_decision(
    now_ms: u64,
    last_activity_ms: u64,
    pending: Option<PendingHeartbeat>,
    idle_age_ms: u64,
    ack_age_ms: u64,
    liveness_bound_ms: u64,
) -> HubHeartbeatSweepDecision {
    // A probe stays outstanding until the connector sends anything that counts
    // as activity. Until then it is neither repeated nor, on its own, grounds
    // for retirement (#2141): a connector need not answer it (AB.6.3), and
    // receiving it restarts the connector's own heartbeat timer, so silence is
    // counted from the probe and must outlast the liveness bound too. Not
    // repeating it keeps that count from restarting for a dead connector.
    if let Some(pending) = pending.filter(|pending| last_activity_ms <= pending.published_at) {
        let silence = now_ms.saturating_sub(pending.published_at);
        return if silence > ack_age_ms && silence > liveness_bound_ms {
            HubHeartbeatSweepDecision::RemoveTimedOut
        } else {
            HubHeartbeatSweepDecision::Keep
        };
    }

    // No probe, or one the connector has since shown it outlived: probe
    // again once this idle period is long enough. Reservation replaces it.
    if now_ms.saturating_sub(last_activity_ms) > idle_age_ms {
        HubHeartbeatSweepDecision::SendRequest
    } else {
        HubHeartbeatSweepDecision::Keep
    }
}

pub(super) async fn send_ack(message_id: u16, sink: &Arc<Mutex<WsSink>>) -> Result<(), Error> {
    let ack = ScMessage {
        function: ScFunction::HeartbeatAck,
        message_id,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: Bytes::new(),
    };
    let mut buf = BytesMut::new();
    encode_sc_message(&mut buf, &ack);
    sink.lock().await.send(Message::Binary(buf.freeze())).await
}

pub(super) fn heartbeat_ack_matches_pending(
    message_id: u16,
    pending: Option<PendingHeartbeat>,
) -> bool {
    pending.is_some_and(|pending| pending.message_id == message_id)
}

pub(super) async fn clear_matching_heartbeat_ack(
    clients: &Clients,
    registered_vmac: Vmac,
    sink: &Arc<Mutex<WsSink>>,
    message_id: u16,
    now_ms: u64,
) {
    let mut map = clients.lock().await;
    let Some(client) = map
        .get_mut(&registered_vmac)
        .filter(|client| Arc::ptr_eq(&client.sink, sink))
    else {
        return;
    };

    if heartbeat_ack_matches_pending(message_id, client.heartbeat.pending) {
        client.heartbeat.pending = None;
        client.last_activity.store(now_ms, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use HubHeartbeatSweepDecision::{Keep, RemoveTimedOut, SendRequest};

    // Liveness bound no larger than the ACK age: the first unanswered probe
    // retires, as before #2141.
    fn ack_bound(
        now: u64,
        last: u64,
        pending: Option<PendingHeartbeat>,
    ) -> HubHeartbeatSweepDecision {
        hub_heartbeat_sweep_decision(now, last, pending, 60, 5, 5)
    }

    // ACK age 5, liveness bound 360, probe published at 100.
    fn live(now: u64, last: u64, pending: Option<PendingHeartbeat>) -> HubHeartbeatSweepDecision {
        hub_heartbeat_sweep_decision(now, last, pending, 60, 5, 360)
    }

    #[test]
    fn sweep_keeps_active_client_without_pending_heartbeat() {
        assert_eq!(ack_bound(100, 80, None), Keep);
    }

    #[test]
    fn sweep_sends_request_to_idle_client_without_pending_heartbeat() {
        assert_eq!(ack_bound(100, 39, None), SendRequest);
    }

    #[test]
    fn sweep_keeps_client_while_pending_heartbeat_is_within_ack_timeout() {
        assert_eq!(ack_bound(104, 30, pending(0x8000)), Keep);
    }

    #[test]
    fn sweep_removes_client_when_pending_heartbeat_exceeds_ack_timeout() {
        assert_eq!(ack_bound(106, 30, pending(0x8000)), RemoveTimedOut);
    }

    #[test]
    fn unanswered_probe_retires_only_after_silence_outlasts_the_liveness_bound() {
        assert_eq!(live(106, 30, pending(0x8000)), Keep, "missed ACK alone");
        assert_eq!(live(460, 30, pending(0x8000)), Keep, "strictly exceeded");
        assert_eq!(live(461, 30, pending(0x8000)), RemoveTimedOut);
        // Activity at the probe's own millisecond may predate it: not proof.
        assert_eq!(live(461, 100, pending(0x8000)), RemoveTimedOut);
        // The larger bound wins when the ACK age is the longer one.
        assert_eq!(
            hub_heartbeat_sweep_decision(461, 30, pending(1), 60, 500, 360),
            Keep
        );
    }

    #[test]
    fn unanswered_probe_is_not_repeated_while_the_connector_stays_silent() {
        // Idle far beyond idle age, but the outstanding probe is not resent:
        // resending would restart the silence count for a dead connector.
        assert_eq!(live(300, 30, pending(0x8000)), Keep);
    }

    #[test]
    fn activity_after_an_unanswered_probe_supersedes_it() {
        // The connector spoke after the probe: never retired for that probe,
        // and probed again only once a fresh idle period passes.
        assert_eq!(live(1_000, 101, pending(0x8000)), SendRequest);
        assert_eq!(live(150, 101, pending(0x8000)), Keep);
        assert_eq!(live(162, 101, pending(0x8000)), SendRequest);
        assert_eq!(ack_bound(106, 101, pending(0x8000)), Keep);
    }

    #[test]
    fn heartbeat_ack_must_match_pending_message_id() {
        assert!(heartbeat_ack_matches_pending(0x8000, pending(0x8000)));
        assert!(!heartbeat_ack_matches_pending(0x8001, pending(0x8000)));
        assert!(!heartbeat_ack_matches_pending(0x8000, None));
    }

    fn pending(message_id: u16) -> Option<PendingHeartbeat> {
        Some(PendingHeartbeat {
            message_id,
            published_at: 100,
        })
    }
}
