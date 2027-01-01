//! One place for the server's authorization decisions (#524).
//!
//! [`ServerPolicy`] answers every "may this peer do this?" question the
//! server asks of an application: the covered mutations, LifeSafetyOperation,
//! DeviceCommunicationControl, both AuditNotification services and changes
//! to a BACnet/SC port's settings. Each
//! method has a documented default, so a policy overrides only what it
//! decides.
//!
//! What stays outside it, and why:
//! - [`MutationPolicy::DenyAll`](crate::mutation::MutationPolicy::DenyAll)
//!   is a static hardening switch on [`ServerConfig`](crate::server::ServerConfig).
//!   It wins over any policy, which isn't asked, and its denials are counted
//!   apart.
//! - DeviceCommunicationControl's password, static
//!   [`DccPolicy`](crate::server::DccPolicy), source restriction and
//!   disable rate limit are settings, not callbacks. The policy is asked
//!   after the password, `DccPolicy` and source checks, and before the rate
//!   limit is charged.
//! - `on_reinitialize` carries out a restart rather than deciding on one,
//!   and runs after the server's own checks.
//! - `on_time_sync` observes a change it can't refuse.
//! - Routing control belongs to the router (`bacnet-network`'s
//!   `ControlAuthorizer`), not to the server.
//!
//! ## Who sent it
//!
//! Every context carries the claimed source addresses, the ingress
//! [`TransportProvenance`], and
//! from those a `principal()`: the [`ScPrincipal`] of the leaf certificate
//! when the request came over a verified direct BACnet/SC connection from
//! the peer that originated it, and `None` otherwise. B/IP, B/IPv6, MS/TP
//! and Ethernet have no principal. Neither does a request a hub relays: the
//! hub authenticated its own TLS client, and the origin's certificate never
//! reaches this node, so the policy can't tell one hub member from another.
//!
//! A routed request (one with an SNET/SADR source) has no principal either,
//! even over a direct connection: the connection authenticates the router
//! that forwarded it, not the device behind it. `forwarding_peer_principal()`
//! returns that router's principal, for a policy that trusts a router with
//! everything it forwards. A source VMAC, UUID or routed SNET/SADR is a
//! claim, never a principal.
//!
//! With `sc-tls`, every context's `certificate()` returns the verified leaf
//! certificate that `principal()` fingerprints, under the same rule, and
//! `forwarding_peer_certificate()` the forwarding peer's. Its metadata gives
//! the subject, issuer and Subject Alternative Names, so a rule can follow a
//! name across certificate renewal instead of listing old and new
//! fingerprints. Allow on a name found rather than deny on one missing, and
//! never log a certificate's contents.
//!
//! So `principal()` means the direct SC peer that sent the NPDU without an
//! SNET. A router that doesn't follow the standard, or an application
//! gateway that re-originates requests, shows its own principal for what it
//! relays: trust a principal as far as everything its holder may relay.
//!
//! SC mutual TLS authenticates a connection; it doesn't authorize a
//! service. Without a policy, any peer a CA admits may use every service
//! the server's defaults allow.
//!
//! ## Calling rules
//!
//! Every method should be quick and free of side effects. For a received
//! request the server calls them on Tokio's blocking pool with no object
//! database guard held (#2032; each method says when it asks), so a slow
//! policy delays only its own request, but a call that never returns keeps
//! the process from exiting. A policy that never blocks can skip the pool
//! and be called on the request task instead, by returning `true` from
//! [`ServerPolicy::decides_inline`], which says when that is safe (#2049).
//! Calls may run concurrently. Returning `false`, or panicking, denies, and
//! the request changes nothing.
//!
//! ```
//! use bacnet_server::mutation::MutationAuthorizationContext;
//! use bacnet_server::ServerPolicy;
//! use bacnet_transport::port::ScPrincipal;
//!
//! /// Writes only from the operator workstation's certificate.
//! struct Site {
//!     operator: ScPrincipal,
//! }
//!
//! impl ServerPolicy for Site {
//!     // One comparison: it never blocks, locks, calls back or does I/O.
//!     fn decides_inline(&self) -> bool {
//!         true
//!     }
//!
//!     fn authorize_mutation(&self, context: &MutationAuthorizationContext) -> bool {
//!         context.principal() == Some(self.operator)
//!     }
//! }
//! ```
//!
//! [`FnPolicy`] builds one from closures instead, keeping the default of
//! every decision it isn't given:
//!
//! ```
//! use bacnet_server::policy::FnPolicy;
//! use bacnet_server::server::BACnetServer;
//!
//! // Remote writes from verified direct SC peers only; LifeSafetyOperation
//! // from anyone. Audit notifications keep denying.
//! let builder = BACnetServer::bip_builder().policy(
//!     FnPolicy::new()
//!         .mutation(|context| context.principal().is_some())
//!         .life_safety_operation(|_| true),
//! );
//! ```

use crate::audit_notification::{
    AuditNotificationAuthorizationContext, UnconfirmedAuditNotificationAuthorizationContext,
};
use crate::device_communication_control::DeviceCommunicationControlAuthorizationContext;
use crate::life_safety::LifeSafetyOperationAuthorizationContext;
use crate::mutation::MutationAuthorizationContext;
use crate::sc_port_change::ScPortChangeContext;
use bacnet_encoding::npdu::NpduAddress;
pub use bacnet_transport::port::ScPrincipal;
use bacnet_transport::port::TransportProvenance;
#[cfg(feature = "sc-tls")]
pub use bacnet_transport::sc_tls::{ScCertificateMetadata, ScPeerCertificate, ScSubjectAltName};
use std::sync::Arc;

/// The originating peer's principal: the direct-SC leaf, unless the request
/// was routed, when the connection only authenticates the forwarding router.
pub(crate) fn originating_principal(
    provenance: &TransportProvenance,
    source_network: Option<&NpduAddress>,
) -> Option<ScPrincipal> {
    source_network
        .is_none()
        .then(|| provenance.principal())
        .flatten()
}

/// The originating peer's verified leaf certificate, under the rule
/// [`originating_principal`] applies (#1965).
#[cfg(feature = "sc-tls")]
pub(crate) fn originating_certificate<'a>(
    provenance: &'a TransportProvenance,
    source_network: Option<&NpduAddress>,
) -> Option<&'a ScPeerCertificate> {
    source_network
        .is_none()
        .then(|| provenance.leaf_certificate())
        .flatten()
}

/// The `certificate()` and `forwarding_peer_certificate()` accessors every
/// policy context has, for a context with `provenance` and
/// `source_network` fields. With `sc-tls` only: no other build has direct
/// SC peers.
macro_rules! certificate_accessors {
    () => {
        /// The verified leaf certificate of the peer that originated the
        /// request: the one [`principal`](Self::principal) fingerprints, for
        /// rules by subject, Subject Alternative Name or issuer, which
        /// survive certificate renewal. `None` exactly when `principal()`
        /// is: other ingress, hub-relayed and routed requests (see
        /// [`crate::policy`]). Its contents are the peer's: don't log them.
        #[cfg(feature = "sc-tls")]
        pub fn certificate(&self) -> Option<&$crate::policy::ScPeerCertificate> {
            $crate::policy::originating_certificate(&self.provenance, self.source_network.as_ref())
        }

        /// The verified leaf certificate of the direct BACnet/SC peer that
        /// handed this request over, a router included when the request
        /// was routed: the one
        /// [`forwarding_peer_principal`](Self::forwarding_peer_principal)
        /// fingerprints. `None` off a verified direct SC connection.
        #[cfg(feature = "sc-tls")]
        pub fn forwarding_peer_certificate(&self) -> Option<&$crate::policy::ScPeerCertificate> {
            self.provenance.leaf_certificate()
        }
    };
}
pub(crate) use certificate_accessors;

/// The server's authorization decisions, each with a documented default.
///
/// See the [module documentation](self) for what it covers, the principal
/// each context carries and the calling rules. Install one with
/// `policy(..)` on a server builder, or in
/// [`ServerConfig::policy`](crate::server::ServerConfig::policy).
///
/// Without any policy installed, the server behaves as these defaults do,
/// except that it allows a covered mutation without decoding it for
/// authorization first; so does a policy whose
/// [`decides_mutations`](Self::decides_mutations) is `false`.
///
/// `Arc<P>` and `Box<P>` are policies when `P` is, so one policy can be
/// shared or boxed.
pub trait ServerPolicy: Send + Sync + 'static {
    /// Whether [`authorize_mutation`](Self::authorize_mutation) decides
    /// anything (default: `true`).
    ///
    /// When `false`, the server never asks it: each covered mutation is
    /// allowed without being decoded for authorization first, and counted as
    /// allowed before the handler runs, exactly as with no policy. A policy
    /// that only decides LifeSafetyOperation or Audit receipt returns `false`
    /// so that mutations keep that path. The server may read it more than
    /// once for one request, so it must give the same answer for the
    /// policy's lifetime.
    fn decides_mutations(&self) -> bool {
        true
    }

    /// Whether [`authorize_sc_port_change`](Self::authorize_sc_port_change)
    /// decides anything (default: `true`).
    ///
    /// When `false`, the server never asks it and refuses each change to a
    /// BACnet/SC port, exactly as with no policy, and its PICS says that no
    /// policy allows one (#2852). A policy that keeps that method's default,
    /// which refuses every change, returns `false` so that the PICS does not
    /// say it is asked. It must give the same answer for the policy's
    /// lifetime.
    fn decides_sc_port_changes(&self) -> bool {
        true
    }

    /// Whether the server may ask this policy on the request task itself,
    /// instead of on Tokio's blocking pool (default: `false`, the pool).
    ///
    /// Each decision for a received request normally takes a trip to the
    /// blocking pool (#2032), so that a policy that blocks holds neither a
    /// runtime worker nor `BACnetServer::stop`. That trip is a task
    /// allocation and two thread hand-offs per request, which a cheap
    /// policy never needed. A policy that returns `true` is called inline,
    /// on the request task, for every method it has (#2049).
    ///
    /// Return `true` only when every one of its methods:
    /// - never blocks or awaits: no lock wait, channel receive, sleep,
    ///   `block_on` or wait on another thread;
    /// - takes no lock the request path may also hold, such as one the
    ///   application holds while it calls into the server;
    /// - never calls back into the server, its database included;
    /// - does no I/O: no files, sockets or blocking log writer.
    ///
    /// Otherwise the call holds the request task, and the runtime worker
    /// under it, for as long as it runs; on a current-thread runtime that
    /// is every task. `stop()` joins every request it admitted, and a
    /// request's abort lands only when its task next yields, so `stop()`
    /// waits for each inline call already running and returns once it does;
    /// one that never returns keeps `stop()` from ending at all. On the
    /// pool, `stop()` ends without waiting. A panic denies either way.
    ///
    /// The server reads this before each decision, so it must give the
    /// same answer for the policy's lifetime.
    fn decides_inline(&self) -> bool {
        false
    }

    /// Whether to carry out one covered mutation (default: allow).
    ///
    /// Asked after DeviceCommunicationControl's checks, request admission,
    /// service decoding and element validation, and before any database
    /// change, COV or event work, or Audit record. A denial writes no Audit
    /// record; it is counted in `BACnetServer::mutation_decision_counters`
    /// and answered SERVICES / SERVICE_REQUEST_DENIED.
    /// [`MutationPolicy::DenyAll`](crate::mutation::MutationPolicy::DenyAll)
    /// denies without asking.
    ///
    /// WritePropertyMultiple asks once per decoded, validated element, in
    /// wire order, up to the first it denies, all before the database is
    /// write-locked and with no database guard held (#2032); the writes
    /// follow under the lock. A denial, or a malformed later element, leaves
    /// the elements before it written. Since every element is asked about
    /// first, the policy can be asked about an element the request never
    /// reaches, when an earlier one fails as it is written. An element whose
    /// object appears between the decisions and the writes, so it was never
    /// asked about, is denied. The other confirmed services ask once, for
    /// the whole decoded request, also with no database guard held.
    ///
    /// Every call for a received request runs on Tokio's blocking pool while
    /// the request waits (#2032), so a policy that blocks delays only that
    /// request: it holds no runtime worker, and `BACnetServer::stop` ends
    /// without waiting for it (the abandoned call finishes on its own and is
    /// ignored). That costs one trip to the pool per request (a
    /// WritePropertyMultiple's elements share one; WriteGroup makes one per
    /// Channel), so keep the policy quick all the same. A call that never
    /// returns keeps its blocking thread after `stop()`, and a Tokio runtime
    /// waits for blocking tasks when it shuts down, so such a policy keeps
    /// the process from exiting. The other `authorize_*` methods for a
    /// received request run the same way. A policy whose
    /// [`decides_inline`](Self::decides_inline) is `true` skips the pool
    /// and is called on the request task instead, under the rules given
    /// there.
    ///
    /// An inbound WriteGroup asks once per Channel it would write, with no
    /// database guard held, no invoke ID and the unconfirmed service in the
    /// context. A denial skips that Channel silently (nothing answers an
    /// unconfirmed request) and writes no Audit record; the other Channels
    /// are decided on their own (#1319).
    fn authorize_mutation(&self, context: &MutationAuthorizationContext) -> bool {
        let _ = context;
        true
    }

    /// Whether to carry out a LifeSafetyOperation (default: deny).
    ///
    /// Asked after the request is validated and its object found, with no
    /// database guard held, on Tokio's blocking pool as
    /// [`authorize_mutation`](Self::authorize_mutation) is (#2032). A denial
    /// is answered SERVICES / SERVICE_REQUEST_DENIED before the object
    /// changes.
    fn authorize_life_safety_operation(
        &self,
        context: &LifeSafetyOperationAuthorizationContext,
    ) -> bool {
        let _ = context;
        false
    }

    /// Whether to carry out a DeviceCommunicationControl request (default:
    /// allow).
    ///
    /// Asked after decoding, the password, the deprecated DISABLE refusal,
    /// the static [`DccPolicy`](crate::server::DccPolicy) and the source
    /// restriction; a request any of them refuses never reaches the policy.
    /// For DISABLE_INITIATION the disable rate limit is charged only after
    /// the policy allows, so a denied requester spends none of that shared
    /// budget. Asked with no lock held, on Tokio's blocking pool as
    /// [`authorize_mutation`](Self::authorize_mutation) is (#2032), before
    /// the timer is replaced or the state changes. A denial is answered SERVICES /
    /// SERVICE_REQUEST_DENIED, changes neither the state nor a running
    /// timer, writes no Audit record and is counted in
    /// `BACnetServer::dcc_outcome_counters` as `policy_denied_total`, which
    /// also counts the static source and rate-limit refusals.
    fn authorize_device_communication_control(
        &self,
        context: &DeviceCommunicationControlAuthorizationContext,
    ) -> bool {
        let _ = context;
        true
    }

    /// Whether to store a ConfirmedAuditNotification in the configured
    /// Audit Log sink (default: deny).
    ///
    /// Asked after the request is decoded and checked against completed
    /// receipts, with no database guard held, on Tokio's blocking pool as
    /// [`authorize_mutation`](Self::authorize_mutation) is (#2032). A denial
    /// is answered SERVICES / SERVICE_REQUEST_DENIED and stores nothing.
    fn authorize_audit_notification(
        &self,
        context: &AuditNotificationAuthorizationContext,
    ) -> bool {
        let _ = context;
        false
    }

    /// Whether to store an UnconfirmedAuditNotification in the configured
    /// Audit Log sink (default: deny).
    ///
    /// Asked after the request is decoded, with no database guard held, on
    /// Tokio's blocking pool as
    /// [`authorize_mutation`](Self::authorize_mutation) is (#2032). A denial
    /// drops the request silently and stores nothing.
    fn authorize_unconfirmed_audit_notification(
        &self,
        context: &UnconfirmedAuditNotificationAuthorizationContext,
    ) -> bool {
        let _ = context;
        false
    }

    /// Whether a peer may change a BACnet/SC port's connection settings,
    /// run its Command, or put such a change into effect (default: deny,
    /// whatever [`authorize_mutation`](Self::authorize_mutation) answers).
    ///
    /// These settings decide whom the device connects to and whom it
    /// accepts, so they have a decision of their own (#2852). It is asked
    /// for a WriteProperty, or a WritePropertyMultiple element, to
    /// SC_Direct_Connect_Initiate_Enable, SC_Direct_Connect_Accept_Enable
    /// or Command of a BACnet/SC Network Port, after `authorize_mutation`
    /// has allowed the write where that is asked, and independently of it:
    /// a server with no policy, one whose
    /// [`decides_mutations`](Self::decides_mutations) is `false`, and one
    /// that allows every mutation all refuse these changes until this
    /// method allows them. A refusal is answered SERVICES /
    /// SERVICE_REQUEST_DENIED and changes nothing.
    ///
    /// A written value waits until a ReinitializeDevice ACTIVATE_CHANGES
    /// or WARMSTART. While a port has values waiting, that request is
    /// asked about here too, after its password, with
    /// [`ScPortChangeKind::Activate`](crate::sc_port_change::ScPortChangeKind::Activate),
    /// the settings that wait and their change generation. A refusal
    /// answers the request SERVICES / SERVICE_REQUEST_DENIED: nothing goes
    /// into effect on any port and the device does not restart. A password
    /// alone never activates these changes, since a hub that relays the
    /// request sees it and can send it again.
    ///
    /// A write to one of the port's certificate Files (AtomicWriteFile, or
    /// its File_Size) is asked about here too, with
    /// [`OperationalCertificate`](crate::sc_port_change::ScPortChangeKind::OperationalCertificate)
    /// or
    /// [`IssuerCertificate`](crate::sc_port_change::ScPortChangeKind::IssuerCertificate):
    /// the device's identity, and whom it trusts. A policy that allows
    /// every kind allows those; match the kinds it means to allow. The
    /// policy is not asked about octets the TLS library does not take as
    /// one certificate, nor about a port that lends a hub: both are
    /// refused first.
    ///
    /// Allow only a requester the device's identity can be trusted to: one
    /// whose [`principal`](ScPortChangeContext::principal) is a certificate
    /// the application knows. A request a hub relayed carries no
    /// principal, so allowing one trusts that hub, and every member it
    /// could speak for, with these settings.
    ///
    /// Asked with no database guard held, on Tokio's blocking pool as
    /// `authorize_mutation` is (#2032), or on the request task for a
    /// policy that [`decides_inline`](Self::decides_inline). A panic
    /// denies. Every decision is counted
    /// (`BACnetServer::sc_port_decision_counters`) and logged, without the
    /// value.
    ///
    /// ```
    /// use bacnet_server::ServerPolicy;
    /// use bacnet_server::sc_port_change::ScPortChangeContext;
    /// use bacnet_transport::port::ScPrincipal;
    ///
    /// /// Only the commissioning tool's certificate changes the port.
    /// struct Site {
    ///     commissioning: ScPrincipal,
    /// }
    ///
    /// impl ServerPolicy for Site {
    ///     fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
    ///         context.principal() == Some(self.commissioning)
    ///     }
    /// }
    /// ```
    fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
        let _ = context;
        false
    }
}

type Decide<C> = Arc<dyn Fn(&C) -> bool + Send + Sync>;

/// A [`ServerPolicy`] made of closures, one per decision. A decision with no
/// closure keeps the trait's default; with no mutation closure it doesn't
/// decide mutations at all ([`ServerPolicy::decides_mutations`]).
///
/// Each closure follows the calling rules of the method it stands for. Its
/// closures run on Tokio's blocking pool unless [`inline`](Self::inline)
/// declares that none of them blocks.
#[derive(Clone, Default)]
pub struct FnPolicy {
    inline: bool,
    mutation: Option<Decide<MutationAuthorizationContext>>,
    life_safety_operation: Option<Decide<LifeSafetyOperationAuthorizationContext>>,
    device_communication_control: Option<Decide<DeviceCommunicationControlAuthorizationContext>>,
    audit_notification: Option<Decide<AuditNotificationAuthorizationContext>>,
    unconfirmed_audit_notification:
        Option<Decide<UnconfirmedAuditNotificationAuthorizationContext>>,
    sc_port_change: Option<Decide<ScPortChangeContext>>,
}

impl FnPolicy {
    /// A policy that decides as the defaults do, until given closures.
    pub fn new() -> Self {
        Self::default()
    }

    /// Have the server call every closure on the request task, not on
    /// Tokio's blocking pool ([`ServerPolicy::decides_inline`]). Only for
    /// closures that keep the rules given there: none blocks, takes a lock
    /// the request path may hold, calls back into the server or does I/O.
    pub fn inline(mut self) -> Self {
        self.inline = true;
        self
    }

    /// Decide mutations with `decide`; see [`ServerPolicy::authorize_mutation`].
    pub fn mutation(
        mut self,
        decide: impl Fn(&MutationAuthorizationContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.mutation = Some(Arc::new(decide));
        self
    }

    /// Decide LifeSafetyOperation with `decide`; see
    /// [`ServerPolicy::authorize_life_safety_operation`].
    pub fn life_safety_operation(
        mut self,
        decide: impl Fn(&LifeSafetyOperationAuthorizationContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.life_safety_operation = Some(Arc::new(decide));
        self
    }

    /// Decide DeviceCommunicationControl with `decide`; see
    /// [`ServerPolicy::authorize_device_communication_control`].
    pub fn device_communication_control(
        mut self,
        decide: impl Fn(&DeviceCommunicationControlAuthorizationContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.device_communication_control = Some(Arc::new(decide));
        self
    }

    /// Decide ConfirmedAuditNotification with `decide`; see
    /// [`ServerPolicy::authorize_audit_notification`].
    pub fn audit_notification(
        mut self,
        decide: impl Fn(&AuditNotificationAuthorizationContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.audit_notification = Some(Arc::new(decide));
        self
    }

    /// Decide UnconfirmedAuditNotification with `decide`; see
    /// [`ServerPolicy::authorize_unconfirmed_audit_notification`].
    pub fn unconfirmed_audit_notification(
        mut self,
        decide: impl Fn(&UnconfirmedAuditNotificationAuthorizationContext) -> bool
        + Send
        + Sync
        + 'static,
    ) -> Self {
        self.unconfirmed_audit_notification = Some(Arc::new(decide));
        self
    }

    /// Decide changes to a BACnet/SC port with `decide`; see
    /// [`ServerPolicy::authorize_sc_port_change`]. Without it every such
    /// change is refused.
    pub fn sc_port_change(
        mut self,
        decide: impl Fn(&ScPortChangeContext) -> bool + Send + Sync + 'static,
    ) -> Self {
        self.sc_port_change = Some(Arc::new(decide));
        self
    }
}

impl<P: ServerPolicy + ?Sized> ServerPolicy for Arc<P> {
    fn decides_mutations(&self) -> bool {
        (**self).decides_mutations()
    }
    fn decides_sc_port_changes(&self) -> bool {
        (**self).decides_sc_port_changes()
    }
    fn decides_inline(&self) -> bool {
        (**self).decides_inline()
    }
    fn authorize_mutation(&self, context: &MutationAuthorizationContext) -> bool {
        (**self).authorize_mutation(context)
    }
    fn authorize_life_safety_operation(
        &self,
        context: &LifeSafetyOperationAuthorizationContext,
    ) -> bool {
        (**self).authorize_life_safety_operation(context)
    }
    fn authorize_device_communication_control(
        &self,
        context: &DeviceCommunicationControlAuthorizationContext,
    ) -> bool {
        (**self).authorize_device_communication_control(context)
    }
    fn authorize_audit_notification(
        &self,
        context: &AuditNotificationAuthorizationContext,
    ) -> bool {
        (**self).authorize_audit_notification(context)
    }
    fn authorize_unconfirmed_audit_notification(
        &self,
        context: &UnconfirmedAuditNotificationAuthorizationContext,
    ) -> bool {
        (**self).authorize_unconfirmed_audit_notification(context)
    }
    fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
        (**self).authorize_sc_port_change(context)
    }
}

impl<P: ServerPolicy + ?Sized> ServerPolicy for Box<P> {
    fn decides_mutations(&self) -> bool {
        (**self).decides_mutations()
    }
    fn decides_sc_port_changes(&self) -> bool {
        (**self).decides_sc_port_changes()
    }
    fn decides_inline(&self) -> bool {
        (**self).decides_inline()
    }
    fn authorize_mutation(&self, context: &MutationAuthorizationContext) -> bool {
        (**self).authorize_mutation(context)
    }
    fn authorize_life_safety_operation(
        &self,
        context: &LifeSafetyOperationAuthorizationContext,
    ) -> bool {
        (**self).authorize_life_safety_operation(context)
    }
    fn authorize_device_communication_control(
        &self,
        context: &DeviceCommunicationControlAuthorizationContext,
    ) -> bool {
        (**self).authorize_device_communication_control(context)
    }
    fn authorize_audit_notification(
        &self,
        context: &AuditNotificationAuthorizationContext,
    ) -> bool {
        (**self).authorize_audit_notification(context)
    }
    fn authorize_unconfirmed_audit_notification(
        &self,
        context: &UnconfirmedAuditNotificationAuthorizationContext,
    ) -> bool {
        (**self).authorize_unconfirmed_audit_notification(context)
    }
    fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
        (**self).authorize_sc_port_change(context)
    }
}

impl std::fmt::Debug for FnPolicy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FnPolicy")
            .field("inline", &self.inline)
            .field("mutation", &self.mutation.is_some())
            .field(
                "life_safety_operation",
                &self.life_safety_operation.is_some(),
            )
            .field(
                "device_communication_control",
                &self.device_communication_control.is_some(),
            )
            .field("audit_notification", &self.audit_notification.is_some())
            .field(
                "unconfirmed_audit_notification",
                &self.unconfirmed_audit_notification.is_some(),
            )
            .field("sc_port_change", &self.sc_port_change.is_some())
            .finish()
    }
}

impl ServerPolicy for FnPolicy {
    /// Only when it was given a mutation closure.
    fn decides_mutations(&self) -> bool {
        self.mutation.is_some()
    }

    /// Only when it was given a closure for them.
    fn decides_sc_port_changes(&self) -> bool {
        self.sc_port_change.is_some()
    }

    /// Only when [`FnPolicy::inline`] said so.
    fn decides_inline(&self) -> bool {
        self.inline
    }

    fn authorize_mutation(&self, context: &MutationAuthorizationContext) -> bool {
        self.mutation.as_ref().is_none_or(|decide| decide(context))
    }

    fn authorize_life_safety_operation(
        &self,
        context: &LifeSafetyOperationAuthorizationContext,
    ) -> bool {
        self.life_safety_operation
            .as_ref()
            .is_some_and(|decide| decide(context))
    }

    fn authorize_device_communication_control(
        &self,
        context: &DeviceCommunicationControlAuthorizationContext,
    ) -> bool {
        self.device_communication_control
            .as_ref()
            .is_none_or(|decide| decide(context))
    }

    fn authorize_audit_notification(
        &self,
        context: &AuditNotificationAuthorizationContext,
    ) -> bool {
        self.audit_notification
            .as_ref()
            .is_some_and(|decide| decide(context))
    }

    fn authorize_unconfirmed_audit_notification(
        &self,
        context: &UnconfirmedAuditNotificationAuthorizationContext,
    ) -> bool {
        self.unconfirmed_audit_notification
            .as_ref()
            .is_some_and(|decide| decide(context))
    }

    fn authorize_sc_port_change(&self, context: &ScPortChangeContext) -> bool {
        self.sc_port_change
            .as_ref()
            .is_some_and(|decide| decide(context))
    }
}

#[cfg(test)]
#[path = "policy_tests.rs"]
mod tests;
