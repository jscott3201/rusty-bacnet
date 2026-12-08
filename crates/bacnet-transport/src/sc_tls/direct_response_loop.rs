//! Sole accepted socket writer with bounded response/control scheduling.
//!
//! **Liveness (#2954).** Only what the peer sends proves it is there: the
//! idle bound runs from the last BVLC frame received, or from the Pong to
//! this side's probe (below), and this side's own writes never extend it.
//! The peer's Pings, and Pongs it was not asked for, don't count either. A peer that has sent nothing for the bound is
//! dropped even while this side keeps writing to it, so a dead connection
//! cannot hold its member's place until TCP gives up.
//!
//! AB.6.3 gives the probing to the initiating peer, whose timer restarts on
//! every BVLC it receives. One this side keeps sending to therefore never
//! probes, and would look dead. So once this side has written since the
//! last frame it received, it asks for itself, once, at half the bound (or
//! at the first write after that), with a pair of probes: a
//! Heartbeat-Request and a WebSocket Ping. An answer to either restarts
//! the bound, as any received BVLC frame does. The pair is needed because
//! Annex AB obliges no initiating peer to answer a Heartbeat-Request, while
//! RFC 6455 (5.5.2) obliges every endpoint to answer a Ping. A peer nobody
//! writes to is left to its own probing, as before.
//!
//! A Pong counts only while a probe pair is outstanding, and then whatever
//! its payload: some WebSocket libraries answer with an empty or altered
//! one, and keeping such peers is what the Ping is for. It buys a peer no
//! more than a BVLC frame would: one restart per pair, and a pair follows
//! only this side's own write. With no pair outstanding a Pong stays a
//! scheduling turn, as every WebSocket control was before, so a stream of
//! unasked Pongs holds nothing. The Ping still carries the
//! Heartbeat-Request's message ID, for a capture to pair them by.
use super::*;
use crate::sc::CLOSE_NORMAL;
use crate::sc::npdu_admission::DirectPeer;
use crate::sc::{ScDisconnectCause as Cause, ScWebSocketErrorKind as Kind};

pub(super) async fn serve_npdu_loop<W>(
    write: &mut W,
    read: &mut W::Read,
    config: &DirectAcceptConfig,
    peer: AdmittedDirectPeer<'_>,
    npdu_tx: &mpsc::Sender<ReceivedNpdu>,
    npdu_admission: &Arc<ScNpduAdmission>,
    responses: &mut mpsc::Receiver<crate::direct_response::ResponseWrite>,
) where
    W: DirectWs,
{
    let AdmittedDirectPeer {
        address: peer_addr,
        member,
        provenance,
        response,
        warnings,
        mut shutdown,
    } = peer;
    let mut retired = member.retirement();
    // An end that is a failure says so to the connection's record (#2852);
    // one after the member was retired changes nothing there.
    let sending = Cause::WebSocket(Kind::Send);
    let mut prefer_send = false;
    let mut idle_deadline = tokio::time::Instant::now() + config.idle_timeout;
    // Whether this side wrote since the last frame it received, and the
    // message ID of the probe pair it sent for that silence, if any.
    let (mut wrote, mut probed) = (false, None::<u16>);
    loop {
        let now = tokio::time::Instant::now();
        if now >= idle_deadline {
            debug!("direct idle timeout, closing {peer_addr}");
            member.lost(&Cause::HeartbeatTimeout);
            socket::close_with(write, Some(CLOSE_NORMAL)).await;
            return;
        }
        // The wait for the next frame ends at the probe, when one is owed,
        // otherwise at the idle bound.
        let probe_at = idle_deadline - config.idle_timeout / 2;
        let owed = wrote && probed.is_none();
        // A member already retired gets no probe: the wait below sees the
        // retirement first and ends the connection in order (#2520).
        if owed && now >= probe_at && !*retired.borrow() {
            let id = member.egress.next_message.fetch_add(1, Ordering::Relaxed);
            let request =
                crate::sc::direct_membership::bare_control(ScFunction::HeartbeatRequest, id);
            let pair = async {
                write.send_data(&request).await?;
                write.send_ping(&id.to_be_bytes()).await
            };
            // Raced against retirement as a data write is; a partial
            // write is never reused either.
            let sent = tokio::select! {
                biased;
                _ = retired.changed() => return,
                sent = tokio::time::timeout(config.connect_timeout, pair) => sent,
            };
            if !matches!(sent, Ok(Ok(()))) {
                warn!("direct liveness probe send error for {peer_addr}");
                member.lost(&sending);
                return;
            }
            probed = Some(id);
            continue;
        }
        let wake = if owed { probe_at } else { idle_deadline };
        let next = tokio::select! {
            biased;
            // Retired, or the listener stops: an orderly end (#2520).
            _ = async {
                tokio::select! {
                    _ = async { if !*retired.borrow_and_update() { let _ = retired.changed().await; } } => {}
                    _ = raised(&mut shutdown) => {}
                }
            } => {
                let mut buf = BytesMut::new();
                encode_sc_message(&mut buf, &crate::sc::direct_membership::disconnect_request());
                let _ = tokio::time::timeout(config.connect_timeout, write.send_data(&buf)).await;
                socket::close_with(write, Some(CLOSE_NORMAL)).await;
                return;
            }
            next = next_event(read, responses, prefer_send, wake) => next,
        };
        let received = match next {
            Event::Write(Some(request)) => {
                prefer_send = false;
                if !request.can_start() {
                    continue;
                }
                if member.with_current(|| request.mark_started()).is_none() {
                    return;
                }
                let result = tokio::select! {
                    biased;
                    _ = retired.changed() => Err(crate::direct_response::unavailable()),
                    result = tokio::time::timeout(config.connect_timeout, write.send_data(&request.bytes)) => {
                        result.ok().and_then(Result::ok).ok_or_else(crate::direct_response::unavailable)
                    }
                };
                let failed = result.is_err();
                let _ = request.done.send(result);
                // A cancelled/failed partial write is never reused.
                if failed {
                    member.lost(&sending);
                    return;
                }
                // A write is no sign of the peer (#2954): the bound stays
                // where the last received frame put it, and the peer is
                // asked for one (see the module note).
                wrote = true;
                continue;
            }
            Event::Write(None) => return,
            Event::Read(result) => {
                prefer_send = true;
                result
            }
        };
        let data = match received {
            Ok(Some(Ok(DirectFrame::Binary(data)))) => data,
            // A Pong while our Ping is outstanding is the peer's sign of
            // life, as a BVLC frame is (see the module note).
            Ok(Some(Ok(DirectFrame::Pong))) if probed.is_some() => {
                idle_deadline = tokio::time::Instant::now() + config.idle_timeout;
                (wrote, probed) = (false, None);
                continue;
            }
            // Other WebSocket controls are scheduling turns, not activity.
            Ok(Some(Ok(DirectFrame::Control | DirectFrame::Pong))) => {
                tokio::task::yield_now().await;
                continue;
            }
            Ok(Some(Ok(DirectFrame::NonBinary))) => {
                crate::warn_throttled!(
                    warnings.frame,
                    "direct non-binary frame from {peer_addr}, closing with 1003"
                );
                socket::refuse_non_binary(write).await;
                member.lost(&Cause::WebSocket(Kind::NonBinaryFrame));
                return;
            }
            Ok(Some(Err(e))) => {
                crate::warn_throttled!(warnings.frame, "direct recv error from {peer_addr}: {e}");
                member.lost(&Cause::WebSocket(Kind::Receive));
                return;
            }
            Ok(None) => {
                member.lost(&Cause::WebSocket(Kind::StreamEnded));
                return;
            }
            // The probe or the idle bound is due: the top of the loop acts.
            Err(_) => continue,
        };
        // Any data frame is the peer's sign of life, a heartbeat answer
        // or a NAK of the probe included.
        idle_deadline = tokio::time::Instant::now() + config.idle_timeout;
        (wrote, probed) = (false, None);
        if data.len() > config.max_bvlc_length as usize {
            crate::warn_throttled!(
                warnings.frame,
                "direct frame exceeds local Max-BVLC-Length, dropping from {peer_addr}"
            );
            continue;
        }
        let msg = match decode_sc_message(&data) {
            Ok(msg) => msg,
            Err(e) => {
                crate::warn_throttled!(warnings.frame, "direct decode error from {peer_addr}: {e}");
                continue;
            }
        };
        match msg.function {
            ScFunction::EncapsulatedNpdu => {
                match direct_must_understand_decision(&msg, &data) {
                    DirectMuDecision::Pass => {}
                    DirectMuDecision::Drop => continue,
                    DirectMuDecision::Nak(nak) => {
                        let mut buf = BytesMut::new();
                        encode_sc_message(&mut buf, &nak);
                        if !matches!(
                            tokio::time::timeout(config.connect_timeout, write.send_data(&buf))
                                .await,
                            Ok(Ok(()))
                        ) {
                            warn!("direct destination-option NAK send error for {peer_addr}");
                            member.lost(&sending);
                            return;
                        }
                        continue;
                    }
                }
                if let Some(npdu) = direct_npdu(&msg, config) {
                    // Verified direct peer: TLS handshake with operational cert
                    // verified + Connect-Request/Accept completed on this
                    // connection; source_mac is that peer's VMAC. Post-handshake
                    // only; direct connections carry unicast only.
                    member.with_current(|| {
                        npdu_admission.admit_direct_peer(
                            npdu_tx,
                            &msg,
                            npdu,
                            DirectPeer {
                                vmac: member.vmac,
                                addr: peer_addr,
                                provenance: provenance.clone(),
                                response: Some(response.clone()),
                            },
                        )
                    });
                }
            }
            ScFunction::DisconnectRequest => {
                member.retire();
                let ack = ScMessage {
                    function: ScFunction::DisconnectAck,
                    message_id: msg.message_id,
                    originating_vmac: None,
                    destination_vmac: None,
                    dest_options: Vec::new(),
                    data_options: Vec::new(),
                    payload: Bytes::new(),
                };
                let mut buf = BytesMut::new();
                encode_sc_message(&mut buf, &ack);
                let _ = tokio::time::timeout(config.connect_timeout, write.send_data(&buf)).await;
                // Answered, the acceptor closes too (AB.6.2.3, #2520).
                socket::close_with(write, Some(CLOSE_NORMAL)).await;
                return;
            }
            ScFunction::DisconnectAck => return,
            // AB.6.3: the initiating peer probes an idle connection and the
            // accepting peer answers (#2127). The frame already refreshed
            // the idle deadline above, so a probing initiator keeps the
            // socket open. A malformed probe gets the shared control NAK or
            // silence instead of an ACK.
            ScFunction::HeartbeatRequest => {
                let reply = match crate::sc_frame::validate_control(
                    &msg,
                    &data,
                    crate::sc_frame::ControlRecipient::HubConnector,
                ) {
                    Ok(()) => crate::sc::direct_membership::bare_control(
                        ScFunction::HeartbeatAck,
                        msg.message_id,
                    )
                    .freeze(),
                    Err(Some(nak)) => nak,
                    Err(None) => continue,
                };
                if !matches!(
                    tokio::time::timeout(config.connect_timeout, write.send_data(&reply)).await,
                    Ok(Ok(()))
                ) {
                    warn!("direct heartbeat reply send error for {peer_addr}");
                    member.lost(&sending);
                    return;
                }
            }
            _ => continue,
        }
    }
}

enum Event {
    Read(Result<Option<Result<DirectFrame, String>>, tokio::time::error::Elapsed>),
    Write(Option<crate::direct_response::ResponseWrite>),
}

// A continuously ready input can precede a queued response by at most one
// WebSocket frame (including Ping/Pong); a full response queue can precede
// control by at most one bounded write.
async fn next_event<R: DirectWsRead>(
    read: &mut R,
    responses: &mut mpsc::Receiver<crate::direct_response::ResponseWrite>,
    prefer_send: bool,
    wake: tokio::time::Instant,
) -> Event {
    if prefer_send {
        tokio::select! {
            biased;
            send = responses.recv() => Event::Write(send),
            read = tokio::time::timeout_at(wake, read.next_frame()) => Event::Read(read),
        }
    } else {
        tokio::select! {
            biased;
            read = tokio::time::timeout_at(wake, read.next_frame()) => Event::Read(read),
            send = responses.recv() => Event::Write(send),
        }
    }
}

#[cfg(test)]
#[path = "direct_response_worker_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "direct_accept_idle_tests.rs"]
mod idle_tests;
