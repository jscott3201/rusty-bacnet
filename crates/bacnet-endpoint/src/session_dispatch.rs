//! Fair selection among the session's single-consumer inputs, and the
//! handling of terminal answers and ingress policy outcomes.
use super::*;
use std::future::poll_fn;
use std::task::Poll;

pub(super) enum DispatchEvent {
    Inbound(ReceivedApdu),
    Terminal(ReceivedApdu),
    Policy(PolicyOutcome),
    Closed,
}

/// The next event, in turn among the ready receivers. Each is polled
/// with `poll_recv` alone, which takes no lock and loses nothing when the
/// future is dropped, so the dispatch loop's `select!` may drop it on
/// cancellation.
pub(super) async fn next_event(parts: &mut DispatchParts, next: &mut usize) -> DispatchEvent {
    poll_fn(|cx| {
        let mut receivers_closed = 0;
        // A continuously ready source gets one turn before the other ready
        // sources. This bounds terminal delay to three selections, even when
        // producers replenish on every turn.
        for offset in 0..3 {
            let index = (*next + offset) % 3;
            let event = match index {
                0 => match parts.inbound.poll_recv(cx) {
                    Poll::Ready(Some(received)) => Some(DispatchEvent::Inbound(received)),
                    Poll::Ready(None) => {
                        receivers_closed += 1;
                        None
                    }
                    Poll::Pending => None,
                },
                1 => match parts.terminal.poll_recv(cx) {
                    Poll::Ready(Some(received)) => Some(DispatchEvent::Terminal(received)),
                    Poll::Ready(None) => {
                        receivers_closed += 1;
                        None
                    }
                    Poll::Pending => None,
                },
                2 => match parts.policy.poll_recv(cx) {
                    Poll::Ready(Some(outcome)) => Some(DispatchEvent::Policy(outcome)),
                    Poll::Ready(None) => {
                        receivers_closed += 1;
                        None
                    }
                    Poll::Pending => None,
                },
                _ => None,
            };
            if let Some(event) = event {
                *next = (index + 1) % 3;
                return Poll::Ready(event);
            }
        }
        if receivers_closed == 3 {
            Poll::Ready(DispatchEvent::Closed)
        } else {
            Poll::Pending
        }
    })
    .await
}

/// An answer in the session's own answer queue. A client's answers go to
/// its seat and a seated server's to its own, so what a lease holds here is
/// an answer whose role has gone.
pub(super) fn handle_terminal(parts: &mut DispatchParts, received: ReceivedApdu) {
    let Ok(apdu) = bacnet_encoding::apdu::decode_apdu(received.apdu.clone()) else {
        let mut counters = parts.shared.counters();
        counters.unclaimed_terminal += 1;
        if let Some(reply_tx) = received.reply_tx {
            drop(reply_tx);
        }
        return;
    };
    // Inbound server transactions never allocate here: requests are not
    // terminal traffic. A Confirmed/Unconfirmed request in this queue is a
    // classifier violation → policy-owned, no coordinator interaction.
    if matches!(
        apdu,
        Apdu::ConfirmedRequest(_) | Apdu::UnconfirmedRequest(_)
    ) {
        let mut counters = parts.shared.counters();
        counters.unclaimed_terminal += 1;
        if let Some(reply_tx) = received.reply_tx {
            drop(reply_tx);
        }
        return;
    }
    // Exactly one shared-coordinator admit per terminal APDU (exact-once
    // terminal claim), by the answer's envelope and the session's known
    // network number. Equal numeric IDs are unambiguous: the admitted
    // lease's owner says whose it is.
    let outcome = parts.coordinator.admit_from_source(
        received.source_mac.as_slice(),
        received.source_network.as_ref(),
        parts.local_network.get(),
        &apdu,
    );
    let admission = match outcome {
        Ok(AdmissionOutcome::Admitted(admission)) => admission,
        Ok(_) => {
            let mut counters = parts.shared.counters();
            counters.unclaimed_terminal += 1;
            if let Some(reply_tx) = received.reply_tx {
                drop(reply_tx);
            }
            return;
        }
        Err(CoordinatorError::StatePoisoned) => {
            let mut counters = parts.shared.counters();
            counters.unclaimed_terminal += 1;
            if let Some(reply_tx) = received.reply_tx {
                drop(reply_tx);
            }
            return;
        }
    };
    // The lease was admitted but has no consumer here: a client's whose
    // seat gave the answer back because the client has gone, or a server's
    // whose seat has gone. Release the exact lease, so exhaustion → release
    // → reuse still holds. That includes a lease on hold after its client's
    // stop (#3024), which this ends early: the device has answered the
    // request, and the first answer is what completes a transaction on the
    // normal path too.
    let _ = parts.coordinator.release(admission.token());
    parts.shared.counters().no_client_role += 1;
    // An answer carries no reply sender; drop one if present.
    if let Some(reply_tx) = received.reply_tx {
        drop(reply_tx);
    }
}

pub(super) fn handle_ingress_policy(shared: &Arc<SessionShared>, outcome: PolicyOutcome) {
    // Policy-outcome ownership: the session counts every classifier outcome
    // (malformed/unsupported/group-source/route-closed) instead of dropping
    // it. What a full queue had no room for never reaches it: ingress counts
    // that by class (#2635).
    let mut counters = shared.counters();
    counters.ingress_policy += 1;
    let _ = outcome.reason;
    // Policy outcomes own the full envelope including a possible one-use
    // reply sender; releasing here preserves single-consumer + one-use
    // ownership without sending bytes.
    if let Some(reply_tx) = outcome.received.reply_tx {
        drop(reply_tx);
    }
    let _ = PolicyReason::MalformedApdu;
}

#[cfg(test)]
#[path = "session_dispatch_tests.rs"]
mod tests;
