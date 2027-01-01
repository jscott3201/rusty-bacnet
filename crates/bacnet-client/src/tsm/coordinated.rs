use bacnet_types::map_hash::BuildMapHasher;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::fmt;
use std::sync::Arc;

use bacnet_encoding::apdu::Apdu;
use bacnet_endpoint_core::coordinator::{
    AdmissionKind, AdmissionOutcome, CanonicalPeer, LeaseMetadata, LeaseToken,
    OutboundTransactionCoordinator, ReserveError, TerminalPolicy,
};
use bacnet_types::MacAddr;
use bacnet_types::enums::ConfirmedServiceChoice;

use super::{
    CompletionOutcome, FinalSegmentIssue, HeldLeases, PendingTransaction, SegmentAckPhase,
    SegmentedResponseAdmission, TransactionOwner, TransactionPhase, TransactionRegistration, Tsm,
    TsmConfig, TsmResponse,
};
use crate::client::ReceiveEnd;

/// A segmented ComplexAck segment as it arrived, before admission.
#[derive(Clone, Copy)]
pub(crate) struct SegmentedAckArrival<'a> {
    /// MAC of the peer the segment came from.
    pub(crate) source_mac: &'a [u8],
    /// Invoke ID the segment answers.
    pub(crate) invoke_id: u8,
    /// Sequence number of this segment.
    pub(crate) sequence_number: u8,
    /// Whether this client advertised acceptance of segmented responses.
    pub(crate) segmented_response_accepted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingRelease {
    Complete,
    Cancel,
    Release,
}

/// What one registration asks for.
struct Registration {
    destination_mac: MacAddr,
    peer: CanonicalPeer,
    service_choice: ConfirmedServiceChoice,
    segmented: bool,
    terminal_policy: TerminalPolicy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoordinatedRegistrationError {
    CoordinatorUnavailable,
    /// The node this client is seated on restricts initiation
    /// (DeviceCommunicationControl, #2617).
    InitiationRestricted,
    /// The client's requests go to its node's source Audit (#2617), which
    /// runs each through a copy that registers with
    /// `Tsm::register_diverted`.
    Diverted,
    /// The client has stopped, or is stopping (#2637).
    Stopped,
    /// The client's own link was closed on purpose under it (#3160).
    LinkStopped,
    /// The client's receive side ended without a stop (#3160).
    ReceiveEnded,
    Reserve(ReserveError),
    DuplicateInvokeId,
}

impl fmt::Display for CoordinatedRegistrationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CoordinatorUnavailable => {
                formatter.write_str("coordinator is unavailable for client transaction")
            }
            Self::InitiationRestricted => {
                let error = bacnet_types::error::Error::InitiationDisabled { sent: false };
                fmt::Display::fmt(&error, formatter)
            }
            Self::Diverted => {
                formatter.write_str("the node's source Audit carries out this request")
            }
            Self::Stopped => formatter.write_str(STOPPED),
            Self::LinkStopped => formatter.write_str(LINK_STOPPED),
            Self::ReceiveEnded => fmt::Display::fmt(&super::receive_ended(false), formatter),
            // A standalone client's share is the whole pool; a node with a
            // server role keeps that role's reserve out of it (#2617).
            Self::Reserve(ReserveError::Exhausted) => formatter
                .write_str("invoke IDs exhausted: none free in the client's share of the pool"),
            Self::Reserve(error) => write!(formatter, "invoke ID coordinator failed: {error}"),
            Self::DuplicateInvokeId => {
                formatter.write_str("coordinator reserved an invoke ID already pending in the TSM")
            }
        }
    }
}

/// Why a stopped client refuses a confirmed request (#2637): it doesn't
/// start again, so [`Lifecycle::Closed`](bacnet_types::error::Lifecycle::Closed).
const STOPPED: &str = "the client stopped: a stopped client does not start again";

/// Why a client whose link was closed on purpose under it refuses a
/// confirmed request (#3160): as closed as after its own stop.
const LINK_STOPPED: &str =
    "the client's link was stopped or closed by its owner: the client does not start again";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CoordinatedCompletion {
    Completed(CompletionOutcome),
    ServiceChoiceMismatch {
        expected: ConfirmedServiceChoice,
        observed: ConfirmedServiceChoice,
    },
    Rejected,
}

#[derive(Debug)]
pub(crate) enum CoordinatedTerminalPhase {
    Active(TransactionOwner),
    FinalSegmentSendPolling {
        owner: TransactionOwner,
        issue: FinalSegmentIssue,
    },
    PrematureSegmentedRequest(TransactionOwner),
    NoTransaction,
}

impl From<CoordinatedRegistrationError> for bacnet_types::error::Error {
    /// The typed [`Error::InitiationDisabled`](bacnet_types::error::Error::InitiationDisabled)
    /// for a refusal DeviceCommunicationControl caused, and a local refusal
    /// with the text of each other (#1833): a coordinator gone or broken
    /// by a panic is closed for good, invoke IDs or lease generations run
    /// out, or one still pending, a limit reached, and a request the node's
    /// source Audit carries out isn't one this client sends itself.
    fn from(error: CoordinatedRegistrationError) -> Self {
        use bacnet_types::error::{Lifecycle, Refusal};
        let refusal = Refusal::new(match error {
            CoordinatedRegistrationError::InitiationRestricted => {
                return Self::InitiationDisabled { sent: false };
            }
            CoordinatedRegistrationError::ReceiveEnded => {
                return super::receive_ended(false);
            }
            CoordinatedRegistrationError::CoordinatorUnavailable => {
                "coordinator is unavailable for client transaction"
            }
            CoordinatedRegistrationError::Diverted => {
                "the node's source Audit carries out this request"
            }
            CoordinatedRegistrationError::Stopped => STOPPED,
            CoordinatedRegistrationError::LinkStopped => LINK_STOPPED,
            CoordinatedRegistrationError::Reserve(ReserveError::Exhausted) => {
                "invoke IDs exhausted: none free in the client's share of the pool"
            }
            CoordinatedRegistrationError::Reserve(ReserveError::GenerationExhausted) => {
                "invoke ID coordinator failed: lease generation exhausted"
            }
            CoordinatedRegistrationError::Reserve(ReserveError::StatePoisoned) => {
                "invoke ID coordinator failed: coordinator state is poisoned"
            }
            CoordinatedRegistrationError::DuplicateInvokeId => {
                "coordinator reserved an invoke ID already pending in the TSM"
            }
        });
        match error {
            CoordinatedRegistrationError::CoordinatorUnavailable
            | CoordinatedRegistrationError::Stopped
            | CoordinatedRegistrationError::LinkStopped
            | CoordinatedRegistrationError::Reserve(ReserveError::StatePoisoned) => {
                Self::State(Lifecycle::Closed, refusal)
            }
            CoordinatedRegistrationError::Diverted => Self::Unsupported(refusal),
            _ => Self::LimitReached(refusal),
        }
    }
}

impl Tsm {
    pub(crate) fn current_owner(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
    ) -> Option<TransactionOwner> {
        let key = (MacAddr::from_slice(source_mac), invoke_id);
        self.pending.get(&key).map(|pending| pending.owner.clone())
    }

    pub(crate) fn new_coordinated(
        config: TsmConfig,
        coordinator: Arc<OutboundTransactionCoordinator>,
    ) -> Self {
        Self {
            config,
            pending: Default::default(),
            leasing: Some(Arc::clone(&coordinator)),
            restricted: false,
            diverted: false,
            stopped: false,
            receive_end: None,
            request_reassembly: None,
            coordinator: Some(coordinator),
        }
    }

    /// Follow the node's DeviceCommunicationControl state (#2617): while
    /// `restricted`, new transactions are refused and a retry falling due
    /// ends its transaction instead. A closed TSM stays closed.
    pub(crate) fn restrict_initiation(&mut self, restricted: bool) {
        self.restricted = restricted;
        self.leasing = self.leasable();
    }

    /// Whether the node this client is seated on restricts initiation now.
    pub(crate) fn initiation_restricted(&self) -> bool {
        self.restricted && self.coordinator.is_some()
    }

    /// Send every later registration to the client's cold path, which
    /// hands the request to the node's source Audit (#2617), or registers
    /// it there for a client that records its requests (#3149).
    /// Transactions already open, and the answers to every one, keep the
    /// coordinator.
    pub(crate) fn divert_registrations(&mut self) {
        self.diverted = true;
        self.leasing = self.leasable();
    }

    /// The coordinator to lease from, or `None` while anything stops
    /// leasing.
    fn leasable(&self) -> Option<Arc<OutboundTransactionCoordinator>> {
        if self.restricted || self.diverted || self.stopped || self.receive_end.is_some() {
            None
        } else {
            self.coordinator.clone()
        }
    }

    /// Why a registration found `leasing` empty: the receive side's end
    /// (#3160), a closed seat, the client's stop, the node's
    /// DeviceCommunicationControl, or the client's diversion to its node's
    /// source Audit, in that order. A seated client's stop closes its seat
    /// as it ends, so from then on it is refused as any closed seat is
    /// (#2637); one whose node lost its link closes its seat too, and is
    /// refused for the receive side's end. A link closed on purpose is
    /// refused as closed, an end nobody asked for as itself, until the
    /// client's own stop: from then on every refusal is the stop's.
    #[cold]
    fn refusal(&self) -> CoordinatedRegistrationError {
        match self.receive_end {
            Some(_) if self.stopped => {}
            Some(end) if end.requested() => return CoordinatedRegistrationError::LinkStopped,
            Some(_) => return CoordinatedRegistrationError::ReceiveEnded,
            None => {}
        }
        match (&self.coordinator, self.stopped, self.restricted) {
            (None, _, _) => CoordinatedRegistrationError::CoordinatorUnavailable,
            (Some(_), true, _) => CoordinatedRegistrationError::Stopped,
            (Some(_), false, true) => CoordinatedRegistrationError::InitiationRestricted,
            (Some(_), false, false) => CoordinatedRegistrationError::Diverted,
        }
    }

    /// The receive side's end nobody asked for (#3160), which a waiter the
    /// end woke names, as a registration refused now would (#3173): a
    /// routing-table query, and a request still waiting for its turn at its
    /// destination on a node that audits it. `None` for an end an owner
    /// asked for, for none, and once the client stopped, whose refusals are
    /// the stop's from then on ([`Self::refusal`]).
    #[cold]
    pub(crate) fn unasked_end(&self) -> Option<ReceiveEnd> {
        match self.receive_end {
            Some(end) if !self.stopped && !end.requested() => Some(end),
            _ => None,
        }
    }

    /// [`Self::register_coordinated_transaction_with_progress`] through the
    /// coordinator itself, while registrations are diverted: the request a
    /// node runs for its audited client (#2617), and each request of a
    /// client that records its requests (#3149). Refused, as every other
    /// registration is, while the node restricts initiation, once the seat
    /// has closed, once the client stopped and once its receive side ended.
    pub(crate) fn register_diverted(
        &mut self,
        destination_mac: MacAddr,
        peer: CanonicalPeer,
        service_choice: ConfirmedServiceChoice,
        segmented: bool,
    ) -> Result<(u8, TransactionRegistration), CoordinatedRegistrationError> {
        let refused = self.restricted || self.stopped || self.receive_end.is_some();
        let coordinator = match (&self.coordinator, refused) {
            (Some(coordinator), false) => coordinator,
            _ => return Err(self.refusal()),
        };
        Self::register_through(
            coordinator,
            &mut self.pending,
            Registration {
                destination_mac,
                peer,
                service_choice,
                segmented,
                terminal_policy: TerminalPolicy::EitherAck,
            },
        )
    }

    pub(crate) fn register_coordinated_transaction_with_progress(
        &mut self,
        destination_mac: MacAddr,
        peer: CanonicalPeer,
        service_choice: ConfirmedServiceChoice,
        segmented: bool,
    ) -> Result<(u8, TransactionRegistration), CoordinatedRegistrationError> {
        self.register_coordinated_transaction_with_policy(
            destination_mac,
            peer,
            service_choice,
            segmented,
            TerminalPolicy::EitherAck,
        )
    }

    pub(crate) fn register_coordinated_transaction_with_policy(
        &mut self,
        destination_mac: MacAddr,
        peer: CanonicalPeer,
        service_choice: ConfirmedServiceChoice,
        segmented: bool,
        terminal_policy: TerminalPolicy,
    ) -> Result<(u8, TransactionRegistration), CoordinatedRegistrationError> {
        let coordinator = self.leasing.as_ref().ok_or_else(|| self.refusal())?;
        Self::register_through(
            coordinator,
            &mut self.pending,
            Registration {
                destination_mac,
                peer,
                service_choice,
                segmented,
                terminal_policy,
            },
        )
    }

    /// Reserve an invoke ID from `coordinator` and enter the transaction
    /// in `pending`: every registration, through whichever slot gave the
    /// coordinator. Inlined, so the registration the request path makes is
    /// the code it was.
    #[inline(always)]
    fn register_through(
        coordinator: &OutboundTransactionCoordinator,
        pending: &mut HashMap<(MacAddr, u8), PendingTransaction, BuildMapHasher>,
        registration: Registration,
    ) -> Result<(u8, TransactionRegistration), CoordinatedRegistrationError> {
        let Registration {
            destination_mac,
            peer,
            service_choice,
            segmented,
            terminal_policy,
        } = registration;
        let metadata = if segmented {
            LeaseMetadata::segmented_requester(peer, service_choice, terminal_policy)
        } else {
            LeaseMetadata::requester(peer, service_choice, terminal_policy)
        };
        let token = coordinator
            .reserve(metadata)
            .map_err(CoordinatedRegistrationError::Reserve)?;
        let invoke_id = token.invoke_id();
        let phase = if segmented {
            TransactionPhase::SegmentedRequest {
                sent_all_segments: false,
            }
        } else {
            TransactionPhase::AwaitingResponse
        };
        let (entry_value, registration) =
            Self::new_pending_transaction(service_choice, phase, token);

        match pending.entry((destination_mac, invoke_id)) {
            Entry::Vacant(entry) => {
                entry.insert(entry_value);
                Ok((invoke_id, registration))
            }
            Entry::Occupied(_) => {
                let _ = coordinator.cancel(token);
                Err(CoordinatedRegistrationError::DuplicateInvokeId)
            }
        }
    }

    pub(crate) fn complete_coordinated_terminal_response(
        &mut self,
        source_mac: &[u8],
        invoke_id: u8,
        owner: Option<&TransactionOwner>,
        peer: &CanonicalPeer,
        apdu: &Apdu,
        response: TsmResponse,
    ) -> CoordinatedCompletion {
        let Some(current_owner) = self.current_owner(source_mac, invoke_id) else {
            return CoordinatedCompletion::Rejected;
        };
        if owner.is_some_and(|owner| !current_owner.same_as(owner)) {
            return CoordinatedCompletion::Rejected;
        }
        match self.claim_coordinated_terminal(source_mac, invoke_id, &current_owner, peer, apdu) {
            Ok(()) => {}
            Err(AdmissionOutcome::ServiceMismatch { expected, observed }) => {
                return CoordinatedCompletion::ServiceChoiceMismatch { expected, observed };
            }
            Err(_) => return CoordinatedCompletion::Rejected,
        }

        let observed_service_choice = match apdu {
            Apdu::SimpleAck(pdu) => Some(pdu.service_choice),
            Apdu::ComplexAck(pdu) if !pdu.segmented => Some(pdu.service_choice),
            Apdu::Error(pdu) => Some(pdu.service_choice),
            Apdu::Reject(_) => None,
            Apdu::Abort(_) => {
                // The device's own Abort, for a request's record (#3149).
                current_owner.note_peer_abort();
                None
            }
            _ => return CoordinatedCompletion::Rejected,
        };
        CoordinatedCompletion::Completed(self.complete_transaction_inner(
            source_mac,
            invoke_id,
            Some(&current_owner),
            observed_service_choice,
            response,
            PendingRelease::Complete,
        ))
    }

    pub(crate) fn coordinated_terminal_phase(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        owner: Option<&TransactionOwner>,
    ) -> CoordinatedTerminalPhase {
        let key = (MacAddr::from_slice(source_mac), invoke_id);
        let Some(pending) = self.pending.get(&key) else {
            return CoordinatedTerminalPhase::NoTransaction;
        };
        if owner.is_some_and(|owner| !pending.owner.same_as(owner)) {
            return CoordinatedTerminalPhase::NoTransaction;
        }
        let current_owner = pending.owner.clone();
        if matches!(
            pending.phase,
            TransactionPhase::SegmentedRequest {
                sent_all_segments: false
            }
        ) {
            if let Some(issue) = pending
                .final_segment_issue
                .as_ref()
                .filter(|issue| issue.is_polling())
            {
                return CoordinatedTerminalPhase::FinalSegmentSendPolling {
                    owner: current_owner,
                    issue: issue.clone(),
                };
            }
            return CoordinatedTerminalPhase::PrematureSegmentedRequest(current_owner);
        }
        CoordinatedTerminalPhase::Active(current_owner)
    }

    pub(crate) fn try_claim_coordinated_terminal(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        owner: &TransactionOwner,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> bool {
        self.claim_coordinated_terminal(source_mac, invoke_id, owner, peer, apdu)
            .is_ok()
    }

    fn claim_coordinated_terminal(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        owner: &TransactionOwner,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> Result<(), AdmissionOutcome> {
        let key = (MacAddr::from_slice(source_mac), invoke_id);
        let Some(pending) = self
            .pending
            .get(&key)
            .filter(|pending| pending.owner.same_as(owner))
        else {
            return Err(AdmissionOutcome::UnknownInvokeId);
        };
        let token = pending.lease;
        let Some(coordinator) = self.coordinator.as_ref() else {
            return Err(AdmissionOutcome::UnknownInvokeId);
        };
        match coordinator.admit(peer, apdu) {
            Ok(AdmissionOutcome::Admitted(admission))
                if admission.kind() == AdmissionKind::Terminal && admission.token() == token =>
            {
                Ok(())
            }
            Ok(outcome) => Err(outcome),
            Err(_) => Err(AdmissionOutcome::UnknownInvokeId),
        }
    }

    pub(crate) fn coordinated_segment_ack_phase(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> SegmentAckPhase {
        let phase = self.segment_ack_phase(source_mac, invoke_id);
        let SegmentAckPhase::SegmentedRequest(owner) = phase else {
            return phase;
        };
        if self.coordinated_nonterminal_admitted(source_mac, invoke_id, &owner, peer, apdu) {
            SegmentAckPhase::SegmentedRequest(owner)
        } else {
            SegmentAckPhase::CoordinatorRejected
        }
    }

    pub(crate) fn coordinated_admit_segmented_complex_ack(
        &mut self,
        source_mac: &[u8],
        invoke_id: u8,
        sequence_number: u8,
        segmented_response_accepted: bool,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> SegmentedResponseAdmission {
        let admission = self.admit_segmented_complex_ack(
            source_mac,
            invoke_id,
            sequence_number,
            segmented_response_accepted,
        );
        self.coordinate_segmented_response_admission(source_mac, invoke_id, peer, apdu, admission)
    }

    pub(crate) fn coordinated_admit_segmented_complex_ack_for_owner(
        &mut self,
        segment: SegmentedAckArrival<'_>,
        owner: &TransactionOwner,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> SegmentedResponseAdmission {
        let SegmentedAckArrival {
            source_mac,
            invoke_id,
            sequence_number,
            segmented_response_accepted,
        } = segment;
        let admission = self.admit_segmented_complex_ack_for_owner(
            source_mac,
            invoke_id,
            sequence_number,
            segmented_response_accepted,
            owner,
        );
        self.coordinate_segmented_response_admission(source_mac, invoke_id, peer, apdu, admission)
    }

    fn coordinate_segmented_response_admission(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        peer: &CanonicalPeer,
        apdu: &Apdu,
        admission: SegmentedResponseAdmission,
    ) -> SegmentedResponseAdmission {
        let SegmentedResponseAdmission::Active(owner) = admission else {
            return admission;
        };
        if self.coordinated_nonterminal_admitted(source_mac, invoke_id, &owner, peer, apdu) {
            SegmentedResponseAdmission::Active(owner)
        } else {
            SegmentedResponseAdmission::CoordinatorRejected
        }
    }

    fn coordinated_nonterminal_admitted(
        &self,
        source_mac: &[u8],
        invoke_id: u8,
        owner: &TransactionOwner,
        peer: &CanonicalPeer,
        apdu: &Apdu,
    ) -> bool {
        let key = (MacAddr::from_slice(source_mac), invoke_id);
        let Some(pending) = self
            .pending
            .get(&key)
            .filter(|pending| pending.owner.same_as(owner))
        else {
            return false;
        };
        let token = pending.lease;
        let Some(coordinator) = self.coordinator.as_ref() else {
            return false;
        };
        matches!(
            coordinator.admit(peer, apdu),
            Ok(AdmissionOutcome::Admitted(admission))
                if admission.kind() == AdmissionKind::NonTerminal && admission.token() == token
        )
    }

    /// End `pending`'s lease, then drop the transaction.
    pub(super) fn release_pending(&self, pending: PendingTransaction, release: PendingRelease) {
        self.release_lease(pending.lease, release);
    }

    /// Give `lease` back to the coordinator as `release` says; nothing
    /// once the seat has closed, which ended every transaction.
    pub(super) fn release_lease(&self, lease: LeaseToken, release: PendingRelease) {
        let Some(coordinator) = self.coordinator.as_ref() else {
            return;
        };
        let _ = match release {
            PendingRelease::Complete => coordinator.complete(lease),
            PendingRelease::Cancel => coordinator.cancel(lease),
            PendingRelease::Release => coordinator.release(lease),
        };
    }

    /// End the transaction `owner` names, whose request's caller dropped
    /// it, as [`Self::cancel_transaction_for_owner`] would, but keep its
    /// invoke ID leased (#3037): a frame of the request may still be
    /// queued on the link, and the ID given back now could go to the next
    /// request to the same device, whose answer the old frame's would then
    /// be taken for. The lease is held as a stopped client's are
    /// ([`held`](super::held)): for the
    /// [`dropped_request_hold`](TsmConfig::dropped_request_hold) from the
    /// request's end, or until the node's link stops. A transaction that
    /// ended some other way first, an answer's included, is left alone, as
    /// is a later one keyed the same. Returns whether `owner`'s
    /// transaction was still open.
    ///
    /// Out of line: only a dropped request's cleanup, on the client's
    /// dispatch task, comes here.
    #[inline(never)]
    pub(crate) fn end_dropped_transaction(
        &mut self,
        destination_mac: &[u8],
        invoke_id: u8,
        owner: &TransactionOwner,
    ) -> bool {
        let key = (MacAddr::from_slice(destination_mac), invoke_id);
        let Entry::Occupied(entry) = self.pending.entry(key) else {
            return false;
        };
        if !entry.get().owner.same_as(owner) {
            return false;
        }
        let pending = entry.remove();
        // As in `release_lease`: with the seat closed, nothing is leased.
        if let Some(coordinator) = self.coordinator.as_ref() {
            super::held::hold_dropped(
                coordinator,
                pending.lease,
                &pending.owner,
                self.config.dropped_request_hold,
            );
        }
        true
    }

    /// End every open transaction: each waiter ends at once. The leases
    /// are not given back here but handed to the caller, which holds them
    /// until the transactions' frames can no longer be sent
    /// ([`HeldLeases`], #3024).
    pub(crate) fn cancel_all_transactions(&mut self) -> HeldLeases {
        // Each transaction's owner goes with its lease: while a request
        // still holds one, a send of it may be in progress.
        let (tokens, owners) = self
            .pending
            .drain()
            .map(|(_, pending)| (pending.lease, pending.owner))
            .unzip();
        HeldLeases::of(self.coordinator.as_ref(), tokens, owners)
    }

    /// The client's receive side ended with `end`, other than by a stop of
    /// the client or of its node (#3160): no answer can arrive, so every
    /// open transaction ends now, not at its timeout, and every later
    /// registration is refused. A link closed on purpose
    /// ([`ReceiveEnd::LinkStopped`]) ends them as a stop does: cut off, and
    /// refused as closed. An end nobody asked for ends them with
    /// [`Error::ReceiveEnded`](bacnet_types::error::Error::ReceiveEnded)
    /// (`sent: true`) and refuses with it (`sent: false`). The leases are
    /// held as a stop holds them, as a send of a request may still be under
    /// way.
    pub(crate) fn end_receive(&mut self, end: ReceiveEnd) -> HeldLeases {
        self.receive_end = Some(end);
        self.leasing = None;
        if end.requested() {
            return self.cancel_all_transactions();
        }
        let (tokens, owners) = self
            .pending
            .drain()
            .map(|(_, pending)| {
                let ended = Box::new(super::receive_ended(true));
                let _ = pending.responder.send(TsmResponse::Failed(ended));
                (pending.lease, pending.owner)
            })
            .unzip();
        HeldLeases::of(self.coordinator.as_ref(), tokens, owners)
    }

    /// The client is stopping (#2637): every open transaction ends now, and
    /// every later registration is refused at once. A request still sending
    /// its frame may yet put it on the wire, so the invoke IDs stay leased
    /// until the caller lets the returned leases go (#3024). The
    /// coordinator stays, so a seat's close still finds it to let go of.
    pub(crate) fn stop_client(&mut self) -> HeldLeases {
        self.stopped = true;
        self.leasing = None;
        self.cancel_all_transactions()
    }

    /// End every open transaction and let go of the coordinator, so each
    /// later registration is refused at once: the seat this TSM's client
    /// ran on has closed (#2617). The caller holds the transactions'
    /// leases, as after [`Self::stop_client`].
    pub(crate) fn close_coordinated(&mut self) -> HeldLeases {
        let held = self.cancel_all_transactions();
        self.coordinator = None;
        self.leasing = None;
        // The node has stopped: so does the reassembly task (#2646). Its
        // join stays, for the client's stop to wait on (#2637).
        if let Some(reassembly) = &self.request_reassembly {
            reassembly.abort();
        }
        held
    }

    /// The coordinator's count of active leases. It panics once the seat has
    /// closed or if the coordinator's lock is poisoned, so a test's check
    /// that every invoke ID is free can't pass on a TSM that no longer
    /// counts (#2924).
    #[cfg(test)]
    pub(crate) fn coordinated_active_count(&self) -> usize {
        self.coordinator
            .as_ref()
            .expect("the seat is open, so the TSM holds its coordinator")
            .active_count()
            .expect("the coordinator's lock is not poisoned")
    }

    #[cfg(test)]
    pub(crate) fn coordinated_token(&self, mac: &[u8], invoke_id: u8) -> Option<LeaseToken> {
        self.pending
            .get(&(MacAddr::from_slice(mac), invoke_id))
            .map(|pending| pending.lease)
    }
}

impl Drop for Tsm {
    fn drop(&mut self) {
        let Some(coordinator) = self.coordinator.as_ref() else {
            return;
        };
        for (_, pending) in self.pending.drain() {
            let _ = coordinator.release(pending.lease);
        }
    }
}
