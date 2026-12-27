//! One record per request, when it ends (#3149).
//!
//! A host that runs many callers through one client installs a
//! [`RequestSink`] ([`ClientOptions::with_request_records`], or a builder's
//! `request_records`) and is then told, once for every confirmed or
//! unconfirmed request the client sends, how that request ended: where it
//! went, which service it was, its invoke ID, how many octets of service
//! data went each way, how long it waited and how long its answer took,
//! and its [`Outcome`]. That includes the requests the client makes for
//! itself, such as a managed COV subscription's renewals ([`Origin`]).
//!
//! The question for this network's number is recorded too, though it is a
//! network-layer message and no service ([`Service::WhatIsNetworkNumber`],
//! #3157): one record for each question sent in a caller's task, by
//! [`BACnetClient::what_is_network_number`], or ahead of the client's first
//! Who-Is or as [`BACnetClient::add_routed_device`] first needs the number.
//! It comes before the record of the request the question goes ahead of. Of
//! callers that need the number at once, the one that sends the question
//! makes the record.
//!
//! # What a record never holds
//!
//! No octet of a request's or an answer's service data, so nothing a
//! service carries (a DeviceCommunicationControl or ReinitializeDevice
//! password, a written value) can reach a sink through it: only lengths,
//! numbers the client assigned and the codes of a refusal.
//!
//! # When the sink is called
//!
//! Synchronously, as the request ends, inside the request's own future and
//! so in the task of whoever made the request (a caller's task-local state
//! is in reach), or where that future is dropped, for a request its caller
//! gave up ([`Outcome::Cancelled`]). The call must be cheap, must not
//! block and must not panic: the request returns to its caller only after
//! it, and a call made where a future is dropped runs inside that drop. A
//! request future dropped while its thread unwinds from a panic makes no
//! record, so a sink is never called during an unwind. [`channel`] makes a
//! sink that queues records for another task and counts the ones a full
//! queue dropped.
//!
//! # What makes no record
//!
//! A call refused before it named a station to send to: an address of the
//! wrong form, or a device the discovery table has no row for
//! ([`Error::UnknownDevice`]). No request existed. An unconfirmed request
//! refused before its send (a closed seat, a station that is no one
//! station) makes none either; one its link refused is
//! [`Outcome::NotSent`]. The same holds for the question for this network's
//! number. Every other network-layer message (a router or routing-table
//! query) and B/IP management requests are not application requests and
//! make none.
//!
//! Nor does what the client's own tasks send with no caller to charge: the
//! question for the network's number after a routed device's I-Am, a link
//! return or an unasked announcement, the router query that checks an
//! answered number, and the Who-Is and router query that check a routed
//! path. An application that must account for each question chooses
//! [`NetworkNumberSource::AskOnCall`] or [`NetworkNumberSource::Given`],
//! where those tasks send none; [`NetworkNumberSource`] lists the frames
//! that stay.
//!
//! # Cost without a sink
//!
//! A confirmed request makes no test of its own for a sink where every
//! request passes: the two it needs ride on tests the request path made
//! before there were records. An unconfirmed request checks once. Nothing
//! is timed, built or kept for a request otherwise.
//!
//! # How a confirmed request is watched
//!
//! The request path (`confirmed_request_inner`) asks first whether the
//! request waits for a turn at its destination. A client with a sink
//! answers that test too (`RequestPacer::stops_at_entry`), and the branch
//! behind it starts the request over through `watch_from_here`, which
//! runs the path inside a task-local scope (`WATCH`) holding the
//! request's `Notes`; the second time the path finds the watch and goes
//! on. Such a client's TSM also refuses each registration, as an audited
//! client's does, so the request registers in the branch every refusal
//! takes (`on_refused`), which leaves the invoke ID in the notes. The
//! path's other steps leave theirs (a retry, a request that never left)
//! from branches that are cold already, and the watch makes the record
//! when the path returns or is dropped.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use bacnet_types::enums::{AbortReason, ErrorClass, ErrorCode};
use bacnet_types::sync::MutexExt;
use tokio::time::Instant;

use super::*;
use crate::tsm::TransactionOwner;

/// Takes the record of each request as it ends
/// ([module docs](self)). Called from the request's own future, or from
/// its drop: keep it cheap, never block in it, and it must not panic.
pub trait RequestSink: Send + Sync + 'static {
    /// One request ended as `record` says.
    fn record(&self, record: RequestRecord);
}

/// How one request ended. See the [module docs](self) for when it is made
/// and what it never holds.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RequestRecord {
    /// Where the request went.
    pub destination: Destination,
    /// The Device instance of the station, when the discovery table has a
    /// row at its address as the request ends.
    pub device_instance: Option<u32>,
    /// The service asked for.
    pub service: Service,
    /// The invoke ID the request went out with. `None` for an unconfirmed
    /// request, for the question for the network's number and for a request
    /// refused before it had one.
    pub invoke_id: Option<u8>,
    /// Who made the request.
    pub origin: Origin,
    /// Octets of service data in the request. Its APDU header (4 octets,
    /// or 6 on each segment; 2 for an unconfirmed request), the NPDU and
    /// the link's framing are not counted. 0 for the question for the
    /// network's number, which carries none.
    pub request_data_octets: usize,
    /// Whether the request was too long for one APDU and was split into
    /// segments, whether or not any of them left. Always `false` for a
    /// request a node's source audit ran in a task of the node's own: its
    /// sending is not seen from the caller's task
    /// ([`Outcome`] lists what else that path cannot say).
    pub request_segmented: bool,
    /// Octets of service data in the acknowledgement, reassembled when it
    /// came in segments; 0 for any other ending. Its APDU headers, the
    /// NPDU and the link's framing are not counted.
    pub response_data_octets: usize,
    /// How many times the whole request was tried again after an APDU
    /// timeout, counted as the retry starts. A segment sent again is not
    /// counted. Always 0 for a
    /// request a node's source audit ran in a task of the node's own.
    pub retries: u8,
    /// From the call to the request being ready to send: its turn at the
    /// destination (the client's minimum request interval) and at a routed
    /// path. For a request that never got that far, the time to its
    /// refusal. Zero for an unconfirmed request and for the question for the
    /// network's number.
    pub waited: std::time::Duration,
    /// From the request being ready to send to its end: the send, any
    /// retries and the wait for the answer. `None` for an unconfirmed
    /// request and for the question for the network's number, for one that
    /// never got that far, and for one a node's source audit ran in a task
    /// of the node's own, whose whole time is in [`waited`](Self::waited).
    pub round_trip: Option<std::time::Duration>,
    /// When the request ended, read as its record was made, before the
    /// sink was called: a time to order records by that holds none of a
    /// queue's delay. The request's call began at `ended_at` less
    /// [`round_trip`](Self::round_trip), when there is one, less
    /// [`waited`](Self::waited). It is on the monotonic clock every
    /// [`std::time::Instant`] in the process shares, read through the
    /// Tokio runtime, so under a paused test clock it follows that clock.
    pub ended_at: std::time::Instant,
    /// How it ended.
    pub outcome: Outcome,
}

/// Where a request went.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Destination {
    /// One station.
    Station {
        /// The station's network; 0 for this link.
        network: u16,
        /// The station's MAC on that network.
        mac: MacAddr,
        /// The router on this link the request went through. `None` for a
        /// station on this link, and for a routed request sent by one
        /// broadcast on this link for its router to take.
        router: Option<MacAddr>,
    },
    /// Every station on this link.
    LocalBroadcast,
    /// Every station on one other network.
    NetworkBroadcast {
        /// The network.
        network: u16,
    },
    /// Every station on every network.
    GlobalBroadcast,
}

/// The service a request asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Service {
    /// A confirmed service.
    Confirmed(ConfirmedServiceChoice),
    /// An unconfirmed service.
    Unconfirmed(UnconfirmedServiceChoice),
    /// No service but a network-layer message: What-Is-Network-Number, the
    /// question for this network's number (Clause 6.4.19), sent in a
    /// caller's task. Its destination is [`Destination::LocalBroadcast`],
    /// or the station [`BACnetClient::what_is_network_number`] was given.
    /// [`NetworkNumberSource`] says when the client sends it by itself.
    WhatIsNetworkNumber,
}

/// Who made a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Origin {
    /// A call on the client, in the caller's task.
    Caller,
    /// The client itself, renewing a managed COV subscription
    /// ([`BACnetClient::manage_cov_subscription`] and its sibling) in the
    /// subscription's own task. No caller's task-local state is there.
    CovRenewal,
    /// The watch hub of `bacnet-ops`, polling the points a device won't
    /// subscribe, in the hub's own task (#3164). A request of a poll that
    /// also carries check reads is a poll.
    WatchPoll,
    /// The watch hub of `bacnet-ops`, reading subscribed points again to
    /// check them against their notifications, in the hub's own task
    /// (#3137, #3164): a request that carries only check reads.
    WatchCheck,
}

impl Origin {
    /// Whether the stack made the request for itself, in a task of its
    /// own, rather than a caller: the client renewing a subscription, or
    /// the watch hub polling or checking points. The hub's requests run
    /// under its own account in `bacnet-ops`, so a record made there
    /// carries that account.
    pub fn is_clients_own(self) -> bool {
        !matches!(self, Self::Caller)
    }
}

/// How a request ended.
///
/// # A request run in a node's task
///
/// A request a node's source audit runs in a task of the node's own is
/// recorded by its caller from the result and the invoke ID alone, and the
/// record guesses nothing it cannot see:
///
/// - [`Outcome::Answered`]'s `segmented` is always `false`;
/// - an abort is by [`AbortedBy::Unknown`], and one with the reason the
///   client's own segment timeout uses is not turned into
///   [`Outcome::Timeout`];
/// - a first send the link refused is [`Outcome::Failed`] with
///   [`FailureCause::Link`], not [`Outcome::NotSent`]: the invoke ID was
///   taken, and that is all the caller's task knows;
/// - [`Outcome::Cancelled`] may have no invoke ID yet for a request that
///   went out, or will: the node's task goes on with it after its caller
///   is gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    /// The device acknowledged it.
    Answered {
        /// The form of the acknowledgement.
        ack: AckKind,
        /// Whether the acknowledgement came in segments.
        segmented: bool,
    },
    /// An unconfirmed request, or the question for the network's number,
    /// left; no answer is waited for.
    Sent,
    /// The device answered with an Error PDU.
    Error {
        /// The error's class.
        class: ErrorClass,
        /// The error's code.
        code: ErrorCode,
    },
    /// The device answered with a Reject PDU.
    Reject {
        /// The reject's reason.
        reason: RejectReason,
    },
    /// The transaction was aborted.
    Abort {
        /// The abort's reason.
        reason: AbortReason,
        /// Which side aborted.
        by: AbortedBy,
    },
    /// No answer came within the APDU timeout, after the retries. A
    /// device's Abort PDU that arrives after the last timeout, in the
    /// moment before the record is made, can still be read as
    /// [`Outcome::Abort`] by the peer: the caller got the timeout.
    Timeout,
    /// Nothing of the request left: it was refused before sending (its
    /// length, its destination, a closed seat, a stop while it waited for
    /// its turn, a receive side that had ended, [`Error::ReceiveEnded`]
    /// with `sent: false`) or its link refused the send.
    NotSent,
    /// The caller dropped the request's future before the request ended.
    /// With an invoke ID in the record, the request may have gone out.
    /// Without one it did not, except for a request a node's source audit
    /// runs in the node's own task, which may have gone out, or still go.
    Cancelled,
    /// The request went out, or may have, and ended another way.
    Failed {
        /// What ended it.
        cause: FailureCause,
    },
}

/// What ended a request that went out, or may have, with no answer the
/// other outcomes name ([`Outcome::Failed`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FailureCause {
    /// A router on the way refused it at the network layer
    /// ([`Error::NetworkRejected`], [`Error::RoutedPathTooLong`]). No
    /// device answered.
    RouterRefused,
    /// The device acknowledged it in a form its service does not take
    /// ([`Error::UnexpectedAck`]).
    WrongAck,
    /// The client, its seat, its node or its link stopped under it
    /// ([`Error::RequestCutOff`], [`Error::State`]).
    Stopped,
    /// The client's receive side ended under it while nobody asked
    /// ([`Error::ReceiveEnded`], #3160): no answer could arrive any more,
    /// and the request may have been carried out.
    /// [`BACnetClient::receive_end`] says how the receive side ended.
    ReceiveEnded,
    /// DeviceCommunicationControl took effect on this node after part of
    /// the request had left ([`Error::InitiationDisabled`]).
    InitiationDisabled,
    /// The link failed a send of it with an I/O error
    /// ([`Error::Transport`]): a later send, a retry or a segment after
    /// the first, or for a request run in a node's task any send, the
    /// first included.
    Link,
    /// Any other end, such as an answer that did not decode.
    Other,
}

/// The form of an acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AckKind {
    /// A Simple-ACK: no data.
    Simple,
    /// A Complex-ACK. An empty one, for a service that takes either form,
    /// reads [`AckKind::Simple`]: the request path keeps only its data.
    Complex,
}

/// Which side aborted a transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AbortedBy {
    /// The device sent an Abort PDU.
    Peer,
    /// This client ended the transaction, such as on a segment it could
    /// not take.
    Client,
    /// Not known: the request ran in a node's task, where the caller's
    /// record cannot see which side aborted.
    Unknown,
}

tokio::task_local! {
    /// The notes of the watched request this task is polling. Not set in
    /// a task that polls none: a client with no sink, and the node's task
    /// that runs a request for another's watch, which makes no record of
    /// its own.
    static WATCH: Arc<Mutex<Notes>>;
    /// Set around a request the client makes for itself.
    static ORIGIN: Origin;
}

/// Run `request`, a request the client makes for itself, so its record
/// says so. A scope inside another takes its place while it runs.
pub(crate) fn own<F: Future>(origin: Origin, request: F) -> impl Future<Output = F::Output> {
    ORIGIN.scope(origin, request)
}

/// Whether no watch is polling this task's request. Asked only by a client
/// with a sink.
#[inline(never)]
pub(super) fn unwatched() -> bool {
    WATCH.try_with(|_| ()).is_err()
}

/// What the request path tells its watch.
#[derive(Default)]
struct Notes {
    /// The invoke ID and the transaction, from registration.
    registered: Option<(u8, TransactionOwner, Instant)>,
    /// Went segmented.
    segmented: bool,
    /// Registered, and then nothing was sent.
    unsent: bool,
    /// Handed to the node's source audit; the cell takes the invoke ID
    /// the node's run of it registers.
    diverted: Option<Arc<OnceLock<u8>>>,
    retries: u8,
}

/// Leave a note with the watch polling this request, if one is.
fn note(write: impl FnOnce(&mut Notes)) {
    let _ = WATCH.try_with(|notes| write(&mut notes.locked()));
}

/// The request registered its transaction: from here it is being sent.
#[inline(never)]
pub(super) fn registered(invoke_id: u8, owner: &TransactionOwner, segmented: bool) {
    note(|notes| {
        // The mark a device's Abort leaves needs the cell made first.
        owner.watch();
        notes.registered = Some((invoke_id, owner.clone(), Instant::now()));
        notes.segmented = segmented;
        notes.unsent = false;
    });
}

/// The registered request was given up before any of it left.
#[inline(never)]
pub(super) fn unsent() {
    note(|notes| notes.unsent = true);
}

/// The request went to the node's source audit, which runs it and leaves
/// the invoke ID it registers in `invoke_id`.
#[inline(never)]
pub(super) fn diverted(invoke_id: &Arc<OnceLock<u8>>) {
    note(|notes| notes.diverted = Some(Arc::clone(invoke_id)));
}

/// The whole request went out again.
#[inline(never)]
pub(super) fn retried() {
    note(|notes| notes.retries = notes.retries.saturating_add(1));
}

/// An unconfirmed request's destination, as its send names it.
#[derive(Clone, Copy)]
pub(super) enum SentTo<'a> {
    Local(&'a [u8]),
    Routed {
        router: Option<&'a [u8]>,
        network: u16,
        mac: &'a [u8],
    },
    LocalBroadcast,
    NetworkBroadcast(u16),
    GlobalBroadcast,
}

impl From<SentTo<'_>> for Destination {
    fn from(to: SentTo<'_>) -> Self {
        match to {
            SentTo::Local(mac) => Self::Station {
                network: 0,
                mac: MacAddr::from_slice(mac),
                router: None,
            },
            SentTo::Routed {
                router,
                network,
                mac,
            } => Self::Station {
                network,
                mac: MacAddr::from_slice(mac),
                router: router.map(MacAddr::from_slice),
            },
            SentTo::LocalBroadcast => Self::LocalBroadcast,
            SentTo::NetworkBroadcast(network) => Self::NetworkBroadcast { network },
            SentTo::GlobalBroadcast => Self::GlobalBroadcast,
        }
    }
}

impl From<ConfirmedTarget<'_>> for Destination {
    fn from(target: ConfirmedTarget<'_>) -> Self {
        match target {
            ConfirmedTarget::Local { mac } => SentTo::Local(mac),
            ConfirmedTarget::Routed {
                router_mac,
                dest_network,
                dest_mac,
                ..
            } => SentTo::Routed {
                router: (router_mac != station::VIA_LOCAL_BROADCAST).then_some(router_mac),
                network: dest_network,
                mac: dest_mac,
            },
        }
        .into()
    }
}

/// A watched confirmed request: makes its record when the request path
/// returns, or [`Outcome::Cancelled`] when it is dropped first.
struct Watch<'a, T: TransportPort + 'static> {
    client: &'a BACnetClient<T>,
    sink: &'a Arc<dyn RequestSink>,
    destination: Option<Destination>,
    service: ConfirmedServiceChoice,
    request_data_octets: usize,
    origin: Origin,
    started: Instant,
    notes: Arc<Mutex<Notes>>,
}

impl<T: TransportPort + 'static> Watch<'_, T> {
    /// Make the record and hand it over; once.
    fn end(&mut self, result: Option<&Result<Bytes, Error>>) {
        let Some(destination) = self.destination.take() else {
            return;
        };
        let now = Instant::now();
        let notes = std::mem::take(&mut *self.notes.locked());
        // Run in the node's task: no transaction of it is in reach here.
        let in_node = notes.registered.is_none() && notes.diverted.is_some();
        let (invoke_id, owner, ready) = match notes.registered {
            Some((invoke_id, owner, at)) => (Some(invoke_id), Some(owner), Some(at)),
            // Run in the node's task: only the invoke ID comes back, and
            // without one the node refused it before it registered.
            None => (
                notes.diverted.and_then(|cell| cell.get().copied()),
                None,
                None,
            ),
        };
        let sent = invoke_id.is_some() && !notes.unsent;
        let outcome = match result {
            None => Outcome::Cancelled,
            Some(Ok(data)) => Outcome::Answered {
                ack: if data.is_empty() && !crate::tsm::takes_complex_ack(self.service) {
                    AckKind::Simple
                } else {
                    AckKind::Complex
                },
                segmented: owner
                    .as_ref()
                    .is_some_and(TransactionOwner::answer_segmented),
            },
            Some(Err(error)) => failure(error, sent, owner.as_ref(), in_node),
        };
        let record = RequestRecord {
            device_instance: self.client.instance_at(&destination),
            destination,
            service: Service::Confirmed(self.service),
            invoke_id,
            origin: self.origin,
            request_data_octets: self.request_data_octets,
            request_segmented: notes.segmented,
            response_data_octets: match result {
                Some(Ok(data)) => data.len(),
                _ => 0,
            },
            retries: notes.retries,
            waited: ready.unwrap_or(now).saturating_duration_since(self.started),
            round_trip: ready.map(|ready| now.saturating_duration_since(ready)),
            ended_at: now.into_std(),
            outcome,
        };
        self.sink.record(record);
    }
}

impl<T: TransportPort + 'static> Drop for Watch<'_, T> {
    fn drop(&mut self) {
        // Not during an unwind: a sink that panicked there would abort the
        // process.
        if !std::thread::panicking() {
            self.end(None);
        }
    }
}

/// The outcome of a request that failed with `error`. `sent`: it had
/// registered, here or in the node's run of it, and was not given up
/// unsent. `in_node`: the node ran it in a task of its own.
fn failure(error: &Error, sent: bool, owner: Option<&TransactionOwner>, in_node: bool) -> Outcome {
    let remote = match error {
        Error::Remote(remote) => *remote,
        Error::Structured { class, code, .. } => RemoteError::Error {
            class: *class,
            code: *code,
        },
        Error::Timeout(_) | Error::RouterBusyTimeout(_) => return Outcome::Timeout,
        Error::RequestCutOff { sent: false }
        | Error::InitiationDisabled { sent: false }
        | Error::ReceiveEnded { sent: false } => {
            return Outcome::NotSent;
        }
        _ if !sent => return Outcome::NotSent,
        other => {
            let cause = match other {
                Error::NetworkRejected(_) | Error::RoutedPathTooLong { .. } => {
                    FailureCause::RouterRefused
                }
                Error::UnexpectedAck { .. } => FailureCause::WrongAck,
                Error::RequestCutOff { .. } | Error::State(..) => FailureCause::Stopped,
                Error::ReceiveEnded { .. } => FailureCause::ReceiveEnded,
                Error::InitiationDisabled { .. } => FailureCause::InitiationDisabled,
                Error::Transport(_) => FailureCause::Link,
                _ => FailureCause::Other,
            };
            return Outcome::Failed { cause };
        }
    };
    match remote {
        RemoteError::Error { class, code } => Outcome::Error { class, code },
        RemoteError::Reject { reason } => Outcome::Reject { reason },
        RemoteError::Abort { reason } => {
            // Only a device's Abort PDU leaves the mark. Without it the
            // abort is this client's own, and its TSM_TIMEOUT is how the
            // wait reports that no answer came.
            if owner.is_some_and(TransactionOwner::peer_aborted) {
                Outcome::Abort {
                    reason,
                    by: AbortedBy::Peer,
                }
            } else if in_node {
                // No mark to read from the node's run: not guessed.
                Outcome::Abort {
                    reason,
                    by: AbortedBy::Unknown,
                }
            } else if reason == AbortReason::TSM_TIMEOUT {
                Outcome::Timeout
            } else {
                Outcome::Abort {
                    reason,
                    by: AbortedBy::Client,
                }
            }
        }
    }
}

/// The boxed request [`BACnetClient::watch_from_here`] returns.
pub(super) type Watched<'a> = Pin<Box<dyn Future<Output = Result<Bytes, Error>> + Send + 'a>>;

impl<T: TransportPort + 'static> BACnetClient<T> {
    /// The Device instance the discovery table has at `destination`.
    fn instance_at(&self, destination: &Destination) -> Option<u32> {
        let Destination::Station { network, mac, .. } = destination else {
            return None;
        };
        let table = self.device_table.lock();
        let (device, _) = table.peer(*network, mac)?;
        Some(device.object_identifier.instance_number())
    }

    /// The request path's start, for a request that stops there
    /// ([module docs](self)): the request started over under a watch that
    /// makes its record, to await in the path's place, or `None` for a
    /// request that goes on as it is. Boxed and out of line: the request
    /// path a client without a sink runs holds none of it.
    ///
    /// `None` for a client with no sink, for a request under a watch
    /// already (this one, come back; or one the node's audit hands back
    /// to run in its caller's task, whose notes reach the watch above
    /// it), and for the copy of a client that runs a request for its
    /// node's source audit, in the node's task: the caller's watch makes
    /// that request's one record, in the caller's task.
    #[cold]
    #[inline(never)]
    pub(super) fn watch_from_here<'a>(
        &'a self,
        target: ConfirmedTarget<'a>,
        service_choice: ConfirmedServiceChoice,
        service_data: &'a [u8],
        attributes: Attributes<'a>,
    ) -> Option<Watched<'a>> {
        let runs_for_another = (self.pacer.audit.get()).is_some_and(source_audit::Role::is_runner);
        let sink = match &self.outcomes {
            Some(sink) if !runs_for_another && unwatched() => sink,
            _ => return None,
        };
        // Boxed as it is made: the watch below then reaches the request
        // path's future only through its vtable, so the path's code stays
        // the one copy a client without a sink polls (#3165).
        let request: Watched<'a> = Box::pin(self.confirmed_request_inner(
            target,
            service_choice,
            service_data,
            attributes,
        ));
        let notes = Arc::new(Mutex::new(Notes::default()));
        let mut watch = Watch {
            client: self,
            sink,
            destination: Some(target.into()),
            service: service_choice,
            request_data_octets: service_data.len(),
            origin: ORIGIN.try_with(|origin| *origin).unwrap_or(Origin::Caller),
            started: Instant::now(),
            notes: Arc::clone(&notes),
        };
        Some(Box::pin(WATCH.scope(notes, async move {
            let result = request.await;
            watch.end(Some(&result));
            result
        })))
    }

    /// An unconfirmed request's send ended with `sent`: make its record.
    /// Called only by a client with a sink.
    #[inline(never)]
    pub(super) fn unconfirmed_ended(
        &self,
        to: SentTo<'_>,
        service: UnconfirmedServiceChoice,
        request_data_octets: usize,
        sent: &Result<(), Error>,
    ) {
        self.sent_once(to, Service::Unconfirmed(service), request_data_octets, sent);
    }

    /// The send of a question for the network's number ended with `sent`,
    /// in its caller's task: make its record (#3157). Called only by a
    /// client with a sink.
    #[cold]
    #[inline(never)]
    pub(super) fn number_question_ended(&self, to: SentTo<'_>, sent: &Result<(), Error>) {
        self.sent_once(to, Service::WhatIsNetworkNumber, 0, sent);
    }

    /// The record of what is sent once with no answer waited for.
    fn sent_once(
        &self,
        to: SentTo<'_>,
        service: Service,
        request_data_octets: usize,
        sent: &Result<(), Error>,
    ) {
        let Some(sink) = &self.outcomes else {
            return;
        };
        let destination = Destination::from(to);
        sink.record(RequestRecord {
            device_instance: self.instance_at(&destination),
            destination,
            service,
            invoke_id: None,
            origin: ORIGIN.try_with(|origin| *origin).unwrap_or(Origin::Caller),
            request_data_octets,
            request_segmented: false,
            response_data_octets: 0,
            retries: 0,
            waited: std::time::Duration::ZERO,
            round_trip: None,
            ended_at: Instant::now().into_std(),
            outcome: match sent {
                Ok(()) => Outcome::Sent,
                Err(_) => Outcome::NotSent,
            },
        });
    }
}

impl ClientOptions {
    /// Hand the record of every request, as it ends, to `sink`
    /// ([`outcome`](self)). Off by default.
    pub fn with_request_records(mut self, sink: Arc<dyn RequestSink>) -> Self {
        self.request_records = Some(sink);
        self
    }
}

/// `request_records` on each builder.
macro_rules! request_records {
    ($([$($param:tt)*] $builder:ty;)*) => {$(
        impl<$($param)*> $builder {
            /// Hand the record of every request, as it ends, to `sink`
            /// ([`outcome`](crate::client::outcome)). Off by default.
            pub fn request_records(mut self, sink: Arc<dyn RequestSink>) -> Self {
                self.options = self.options.with_request_records(sink);
                self
            }
        }
    )*};
}

request_records! {
    [T: TransportPort + 'static] ClientBuilder<T>;
    [] BipClientBuilder;
}

#[cfg(feature = "ipv6")]
request_records! { [] Bip6ClientBuilder; }

#[cfg(feature = "sc-tls")]
request_records! { [] ScClientBuilder; }

/// A snapshot of a [`ChannelSink`]'s counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ChannelCounters {
    /// Records queued for the receiver.
    pub delivered: u64,
    /// Records dropped because the queue was full, or its receiver gone.
    pub dropped: u64,
}

/// A sink that queues each record for a receiver and never waits: a record
/// that finds the queue full is dropped and counted. From [`channel`];
/// clones share the queue and the counts.
///
/// Generic over the record so a layer above, which adds to the client's
/// record, can queue its own.
pub struct ChannelSink<R = RequestRecord> {
    tx: mpsc::Sender<R>,
    counts: Arc<Counts>,
}

#[derive(Default)]
struct Counts {
    delivered: AtomicU64,
    dropped: AtomicU64,
}

impl<R> Clone for ChannelSink<R> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            counts: Arc::clone(&self.counts),
        }
    }
}

impl<R> std::fmt::Debug for ChannelSink<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChannelSink")
            .field("counters", &self.counters())
            .finish()
    }
}

impl<R> ChannelSink<R> {
    /// Queue `record`, or drop and count it when the queue is full.
    pub fn push(&self, record: R) {
        let count = match self.tx.try_send(record) {
            Ok(()) => &self.counts.delivered,
            Err(_) => &self.counts.dropped,
        };
        count.fetch_add(1, Ordering::Relaxed);
    }

    /// The counts so far.
    pub fn counters(&self) -> ChannelCounters {
        ChannelCounters {
            delivered: self.counts.delivered.load(Ordering::Relaxed),
            dropped: self.counts.dropped.load(Ordering::Relaxed),
        }
    }
}

impl RequestSink for ChannelSink<RequestRecord> {
    fn record(&self, record: RequestRecord) {
        self.push(record);
    }
}

/// A sink with a queue of `capacity` records (at least one) and the
/// receiver that takes them. Keep a clone of the sink to read its
/// [`counters`](ChannelSink::counters).
pub fn channel<R>(capacity: usize) -> (ChannelSink<R>, mpsc::Receiver<R>) {
    let (tx, rx) = mpsc::channel(capacity.max(1));
    let sink = ChannelSink {
        tx,
        counts: Arc::default(),
    };
    (sink, rx)
}

#[cfg(test)]
#[path = "outcome_tests.rs"]
mod tests;
