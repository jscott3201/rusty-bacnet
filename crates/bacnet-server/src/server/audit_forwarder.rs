//! Immediate best-effort forwarding after durable receipt, never an outbox.

use super::device_bindings::BindingFreshness;
use super::event_recipient_route::{ConfirmedRecipientRoute, RecipientRoute};
use super::notification_transactions::{NotificationWorkerResult, run_notification_worker};
use super::*;
use bacnet_objects::database::LocalDevice;
use bacnet_objects::host::{AuditLogForwarding, AuditStatusUpdates, OwedForward};
use bacnet_types::constructed::BACnetAuditNotification;
use tokio::sync::OwnedSemaphorePermit;

const DEADLINE: Duration = Duration::from_secs(3);

/// The configured route to the parent Audit Log's device. The parent must
/// name a device other than this one ([`ObjectDatabase::local_device`]), and
/// this device must have a concrete identity to tell the two apart. A
/// binding routed through `local_network`, this network's own number when
/// known, is taken as the local one it is (#1358), so the copy goes to the
/// parent's MAC with no DNET. A binding at a group address of the link
/// (`is_group`) gives no route, so no copy goes there (#1493).
fn resolve(
    profile: &AuditLogForwarding,
    local: Option<LocalDevice>,
    bindings: &DeviceBindingTable,
    local_mac: &[u8],
    local_network: Option<u16>,
    is_group: impl Fn(&[u8]) -> bool,
) -> Option<ConfirmedRecipientRoute> {
    let parent = profile.parent();
    let device = parent.device_identifier?;
    let local = local?;
    if device.object_type() != ObjectType::DEVICE
        || local.is_local(Some(device))
        || parent.object_identifier.object_type() != ObjectType::AUDIT_LOG
    {
        return None;
    }
    let route = RecipientRoute::from_device_resolution(bindings.resolve_at(
        &device,
        runtime_clock::now(),
        &is_group,
    ))
    .localize(local_network, &is_group, &is_group)
    .into_confirmed(&is_group)
    .ok()?;
    if route.freshness != Some(BindingFreshness::Configured)
        || route.local_target.as_deref() == Some(local_mac)
    {
        return None;
    }
    Some(route)
}

/// This device, while its Device object is in the database: the identity's
/// once the server has bound it (#2227). Without that object there is no
/// device to tell a parent from, so forwarding stays unconfigured, as it
/// does in a database without any Device.
fn present_local(db: &ObjectDatabase) -> Option<LocalDevice> {
    let local = db.local_device();
    local
        .identifier()
        .is_some_and(|device| db.get(&device).is_some())
        .then_some(local)
}

pub(super) fn initialize<T: TransportPort>(
    db: &ObjectDatabase,
    config: &ServerConfig,
    bindings: &DeviceBindingTable,
    transport: &T,
) {
    if let Some(profile) = config
        .audit_notification_sink
        .filter(|sink| sink.object_type() == ObjectType::AUDIT_LOG)
        .and_then(|sink| db.get(&sink))
        .and_then(|object| object.audit_log().and_then(|log| log.forwarding()))
    {
        // Before the link starts, while no local network number is known.
        profile.status().set_configured(
            resolve(
                &profile,
                present_local(db),
                bindings,
                transport.local_mac(),
                None,
                |mac| transport.is_group_destination(mac),
            )
            .is_some(),
        );
    }
}

/// The forwards one commit allows, started once the database guard is
/// released: the held notifications the log has stored since the last
/// start (#3088), then the batch's own payload, if it changed records.
pub(super) struct ForwardBatch {
    profile: Arc<AuditLogForwarding>,
    local: Option<LocalDevice>,
    payload: Option<Bytes>,
}

impl ForwardBatch {
    pub(super) fn after_commit(
        db: &ObjectDatabase,
        sink: ObjectIdentifier,
        changed: bool,
        payload: Bytes,
    ) -> Option<Self> {
        if !changed {
            return None;
        }
        let mut forward = Self::held(db, sink)?;
        forward.payload = Some(payload);
        Some(forward)
    }

    /// The forward of held notifications `sink` stored and owes its parent
    /// log, for a pass that stored them (#3088): `None` when the sink
    /// forwards nowhere. Starting it sends nothing when nothing is owed.
    pub(super) fn held(db: &ObjectDatabase, sink: ObjectIdentifier) -> Option<Self> {
        Some(Self {
            profile: db
                .get(&sink)?
                .audit_log()
                .and_then(|log| log.forwarding())?,
            local: present_local(db),
            payload: None,
        })
    }

    // Called only after the database guard has been released. Admission never
    // waits, and workers belong to the existing joined shutdown owner. A
    // forward is a ConfirmedAuditNotification, which Clause 16.1 leaves
    // running under DISABLE_INITIATION, so DCC state never holds it back.
    //
    // What the profile owes goes first (#3088): held notifications,
    // re-encoded into as many requests as the APDU limit needs, and
    // requests not sent yet. They are sent under the profile's hand-off
    // lock, so a forward another task starts meanwhile goes after them:
    // the parent is sent records in numbering order, as far as concurrent
    // workers keep it. While anything stays owed, the batch's own payload
    // is queued behind it rather than sent. That order holds within one
    // start, not across a guard release: a batch stored before a held
    // chunk can reach the parent after it when the pass, which stored the
    // chunk, gets to its start first once both have released the guard.
    //
    // An owed request is sent only while half the shared Audit permits
    // stay free after it (`try_admit_audit_above_reserve`); the rest stays
    // owed, in order, for the next pass (once a second) or batch. So one
    // call sends at most `AUDIT_RESERVE` (32) requests, which bounds the
    // encoding and sends done here under the hand-off's std mutex.
    #[inline(never)]
    pub(super) fn start<T: TransportPort + 'static>(
        self,
        network: &Arc<NetworkLayer<T>>,
        transactions: &Arc<NotificationTransactions>,
        bindings: &Arc<RwLock<DeviceBindingTable>>,
        max_apdu: u32,
    ) {
        let Self {
            profile,
            local,
            payload,
        } = self;
        let forwarder = Forwarder {
            profile: &profile,
            local,
            network,
            transactions,
            bindings,
            max_apdu,
        };
        let send = |payload: Bytes, permit| forwarder.send(payload, permit);
        profile.owed(|owed| {
            while !owed.is_empty() {
                let Some(permit) = transactions.try_admit_audit_above_reserve() else {
                    break;
                };
                match owed.pop_front() {
                    Some(OwedForward::Request(payload)) => send(payload, Some(permit)),
                    Some(OwedForward::Held(held)) => {
                        for payload in held_payloads(held, request_limit(max_apdu))
                            .into_iter()
                            .rev()
                        {
                            owed.push_front_request(payload);
                        }
                    }
                    None => {}
                }
            }
            let Some(payload) = payload else {
                return;
            };
            if owed.is_empty() {
                send(payload, transactions.try_admit_audit().ok());
            } else if !owed.push_back_request(payload) {
                // Past the hand-off's bound: a failed forward, as a held
                // chunk past it is.
                Completion::new(Arc::clone(&profile)).finish(false);
            }
        });
    }
}

/// The most octets of service request one unsegmented confirmed request
/// carries within `max_apdu`, after its four-octet header.
fn request_limit(max_apdu: u32) -> usize {
    (max_apdu as usize).saturating_sub(4)
}

/// Held notifications re-encoded as AuditNotification service requests of
/// at most `limit` octets each, in order: each holds as many as fit. A
/// notification too long to fit alone is a request of its own, which
/// [`Forwarder::send`] then refuses as too long, a failed forward as on the request
/// path.
pub(super) fn held_payloads(held: Vec<BACnetAuditNotification>, limit: usize) -> Vec<Bytes> {
    // The service request is the notifications inside context tag [0]: an
    // opening and a closing tag of one octet each.
    const FRAMING: usize = 2;
    let mut payloads = Vec::new();
    let mut body = BytesMut::new();
    let mut each = BytesMut::new();
    let mut flush = |body: &mut BytesMut| {
        let mut payload = BytesMut::with_capacity(body.len() + FRAMING);
        bacnet_encoding::tags::encode_opening_tag(&mut payload, 0);
        payload.extend_from_slice(body);
        bacnet_encoding::tags::encode_closing_tag(&mut payload, 0);
        payloads.push(payload.freeze());
        body.clear();
    };
    for notification in &held {
        each.clear();
        // Held only once it encoded, so this does not fail.
        if bacnet_encoding::constructed::encode_audit_notification(notification, &mut each).is_err()
        {
            continue;
        }
        if !body.is_empty() && FRAMING + body.len() + each.len() > limit {
            flush(&mut body);
        }
        body.extend_from_slice(&each);
    }
    if !body.is_empty() {
        flush(&mut body);
    }
    payloads
}

/// What one forward's start needs besides its payload and permit.
struct Forwarder<'a, T: TransportPort + 'static> {
    profile: &'a Arc<AuditLogForwarding>,
    local: Option<LocalDevice>,
    network: &'a Arc<NetworkLayer<T>>,
    transactions: &'a Arc<NotificationTransactions>,
    bindings: &'a Arc<RwLock<DeviceBindingTable>>,
    max_apdu: u32,
}

impl<T: TransportPort + 'static> Forwarder<'_, T> {
    /// Start one forward of `payload` on `permit`, the Audit permit admitted
    /// for it: a failed best-effort attempt, which sets COMMUNICATION_FAILURE,
    /// when it cannot start (with no permit among other reasons).
    fn send(&self, payload: Bytes, permit: Option<OwnedSemaphorePermit>) {
        let Self {
            profile,
            local,
            network,
            transactions,
            bindings,
            max_apdu,
        } = *self;
        let completion = Completion::new(Arc::clone(profile));
        let deadline = tokio::time::Instant::now() + DEADLINE;
        // No waiting permit, retry, or AuditingFailure producer.
        let Some(permit) = permit else {
            return;
        };
        // Resolve synchronously before spawn: contention is a failed best-effort
        // attempt, not permission to accumulate tasks waiting for bindings.
        let Ok(bindings) = bindings.try_read() else {
            return;
        };
        let route = resolve(
            profile,
            local,
            &bindings,
            network.local_mac(),
            network.local_network_number().get(),
            |mac| network.transport().is_group_destination(mac),
        );
        drop(bindings);
        profile.status().set_configured(route.is_some());
        let Some(route) = route else {
            return;
        };
        // Four-octet unsegmented confirmed header; preserve the original service
        // bytes (including every optional notification field), not merged records.
        if payload.len() > request_limit(max_apdu) {
            return;
        }
        let Ok((operation, receiver)) = transactions.reserve(
            route.canonical_peer.clone(),
            ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
        ) else {
            return;
        };
        let pdu = Apdu::ConfirmedRequest(ConfirmedRequestPdu {
            segmented: false,
            more_follows: false,
            segmented_response_accepted: false,
            max_segments: None,
            max_apdu_length: apdu::max_apdu_header_at_or_below(max_apdu)
                .expect("validated local APDU capacity"),
            invoke_id: operation.invoke_id(),
            sequence_number: None,
            proposed_window_size: None,
            service_choice: ConfirmedServiceChoice::CONFIRMED_AUDIT_NOTIFICATION,
            service_request: payload,
        });
        let mut bytes = BytesMut::new();
        if encode_apdu(&mut bytes, &pdu).is_err() {
            return;
        }
        route.record_next_hop(&operation);
        let network = Arc::clone(network);
        transactions.spawn(async move {
            let _permit = permit;
            let delivered = tokio::time::timeout_at(
                deadline,
                run_notification_worker(operation, receiver, DEADLINE, 0, |_| async {
                    // timeout_at polls its inner future first. Do not initiate
                    // I/O if scheduling consumed the entire delivery budget.
                    if tokio::time::Instant::now() >= deadline {
                        return Err(forwarding_deadline_expired());
                    }
                    match (&route.local_target, &route.remote) {
                        (Some(mac), None) => {
                            network
                                .send_apdu(&bytes, mac, true, NetworkPriority::Normal)
                                .await
                        }
                        (None, Some((net, mac, Some(router)))) => {
                            network
                                .send_apdu_routed(
                                    &bytes,
                                    *net,
                                    mac,
                                    router,
                                    true,
                                    NetworkPriority::Normal,
                                )
                                .await
                        }
                        _ => Err(route.unplaced()),
                    }
                }),
            )
            .await
            .is_ok_and(|result| result == NotificationWorkerResult::Ack);
            completion.finish(delivered);
        });
    }
}

/// A forwarded record whose delivery budget ran out before its send began
/// (#1833): nothing was sent. The link took too long to reach it, an I/O
/// timeout of this side, not [`Error::Timeout`], which says a peer gave no
/// answer. Only the delivery's own bookkeeping reads it.
#[cold]
#[inline(never)]
pub(super) fn forwarding_deadline_expired() -> Error {
    Error::Transport(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        "audit forwarding deadline expired",
    ))
}

struct Completion {
    profile: Arc<AuditLogForwarding>,
    epoch: bacnet_objects::host::AuditDeliveryToken,
    finished: bool,
}

impl Completion {
    fn new(profile: Arc<AuditLogForwarding>) -> Self {
        Self {
            epoch: profile.status().begin_delivery(),
            profile,
            finished: false,
        }
    }
    fn finish(mut self, success: bool) {
        self.profile.status().complete_delivery(self.epoch, success);
        self.finished = true;
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if !self.finished {
            self.profile.status().complete_delivery(self.epoch, false);
        }
    }
}
