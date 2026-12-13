//! Server policy types for changes to a BACnet/SC port (#2852): what
//! [`ServerPolicy::authorize_sc_port_change`](crate::ServerPolicy::authorize_sc_port_change)
//! is asked about, and the count of its decisions.

use std::sync::atomic::{AtomicU64, Ordering};

use bacnet_encoding::npdu::NpduAddress;
pub use bacnet_objects::network_port::ScPortChangeKind;
use bacnet_transport::port::TransportProvenance;
use bacnet_types::MacAddr;

use crate::mutation::MutationTrust;

/// Who asks to change a BACnet/SC port's settings, or to put such a change
/// into effect, and which change it is, as supplied to
/// [`ServerPolicy::authorize_sc_port_change`](crate::ServerPolicy::authorize_sc_port_change).
///
/// The addresses are claims. Only the certificate accessors are verified,
/// and only for a request that came over a direct BACnet/SC connection
/// from the peer that originated it; a request a hub relayed, or a router
/// forwarded, carries no principal (see [`crate::policy`]). The context
/// never carries the value written to a setting, nor an octet written to
/// a certificate File. The value written to Command is no setting: it
/// names the operation asked for, and is in [`kind`](Self::kind).
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScPortChangeContext {
    /// Immediate data-link peer (or router) address.
    pub source_mac: MacAddr,
    /// Originating NPDU source when the request was routed.
    pub source_network: Option<NpduAddress>,
    /// Immutable ingress snapshot, retained after the admitting connection closes.
    pub provenance: TransportProvenance,
    /// Reassembled ingress scope; not peer or leaf identity.
    pub trust: MutationTrust,
    /// Confirmed-request invoke identifier.
    pub invoke_id: u8,
    /// Which Network Port would change: its instance number.
    pub port: u32,
    /// What would change.
    pub kind: ScPortChangeKind,
    /// For [`ScPortChangeKind::Activate`], which settings wait to go into
    /// effect; empty for any other kind.
    pub pending: Vec<ScPortChangeKind>,
    /// For [`ScPortChangeKind::Activate`], the port's change generation
    /// the decision is for: the activation goes in only while what waits
    /// is what waited when this was asked. `None` for any other kind.
    pub generation: Option<u64>,
}

impl ScPortChangeContext {
    /// The principal of the peer that originated the request: the verified
    /// leaf certificate of a direct BACnet/SC connection, when the request
    /// carries no routed source. `None` for other ingress, hub-relayed and
    /// routed requests included (see [`crate::policy`]).
    pub fn principal(&self) -> Option<bacnet_transport::port::ScPrincipal> {
        crate::policy::originating_principal(&self.provenance, self.source_network.as_ref())
    }

    /// The principal of the direct BACnet/SC peer that handed this request
    /// over, a router included when the request was routed; `None` off a
    /// verified direct SC connection. Trusting it trusts everything that
    /// peer forwards.
    pub fn forwarding_peer_principal(&self) -> Option<bacnet_transport::port::ScPrincipal> {
        self.provenance.principal()
    }

    crate::policy::certificate_accessors!();

    /// The immediate direct-SC hop's verified leaf and connection incarnation:
    /// for a routed request, the router that forwarded it. Absent off a
    /// verified direct SC connection. Separate from claimed addresses.
    pub fn direct_sc_identity(&self) -> Option<bacnet_transport::port::DirectScIdentity> {
        self.provenance.direct_sc_identity()
    }
}

impl std::fmt::Debug for ScPortChangeContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScPortChangeContext")
            .field("source_mac_len", &self.source_mac.len())
            .field(
                "source_network",
                &self
                    .source_network
                    .as_ref()
                    .map(|source| (source.network, source.mac_address.len())),
            )
            .field("provenance", &self.provenance)
            .field("principal", &self.principal().is_some())
            .field("trust", &self.trust)
            .field("invoke_id", &self.invoke_id)
            .field("port", &self.port)
            .field("kind", &self.kind)
            .field("pending", &self.pending)
            .field("generation", &self.generation)
            .finish_non_exhaustive()
    }
}

/// Whether a server puts changes written to its BACnet/SC ports into
/// effect, as its start decided (design note §6.6): read it with
/// [`BACnetServer::sc_port_activation`](crate::server::BACnetServer::sc_port_activation).
/// Anything but [`Activates`](Self::Activates) leaves each port's
/// direct-connect settings, Command and certificate Files read-only, and
/// the start logs why: at warn for [`StorageRefused`](Self::StorageRefused)
/// and [`LinkNamesNoCertificates`](Self::LinkNamesNoCertificates).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScPortActivation {
    /// It does: it answers ReinitializeDevice, has storage
    /// ([`ServerConfig::sc_port_persistence`](crate::server::ServerConfig::sc_port_persistence)),
    /// and its start saved each port that can take a change to that
    /// storage.
    Activates,
    /// It has no ReinitializeDevice handler or no storage.
    #[default]
    NotConfigured,
    /// None of its BACnet/SC ports can take a change: it holds none (or
    /// another lease holds them), or each claims a revision below 24,
    /// shares its link with another port, or has a link that can't change.
    NoPortTakesChanges,
    /// The link of a port that can take a change names no certificates it
    /// runs (`ScPortStatus::certificates`), so the start had nothing to
    /// keep: storage was not asked.
    LinkNamesNoCertificates {
        /// The port whose link names none.
        port: bacnet_types::primitives::ObjectIdentifier,
    },
    /// The start's save to storage failed, so a change could not be kept
    /// past a restart: the port, and the storage's error. The file backend
    /// refuses a directory it can't synchronize, a directory or file whose
    /// owner or mode it does not take, and on Windows every save (#3078).
    StorageRefused {
        /// The port whose save failed.
        port: bacnet_types::primitives::ObjectIdentifier,
        /// What the storage said.
        error: String,
    },
}

impl ScPortActivation {
    /// Whether the server puts written changes into effect.
    pub fn activates(&self) -> bool {
        *self == Self::Activates
    }
}

/// Saturating lifetime totals of the decisions on one kind of change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScPortKindCounters {
    /// Allowed by the installed policy.
    pub allow_total: u64,
    /// Refused: by the policy, by its panic, because no policy is
    /// installed, under
    /// [`MutationPolicy::DenyAll`](crate::mutation::MutationPolicy::DenyAll),
    /// or because the change was reached with no decision made for it.
    pub deny_total: u64,
}

/// The decisions the server made on changes to its BACnet/SC ports, by
/// kind: local telemetry, as
/// [`MutationDecisionCounters`](crate::mutation::MutationDecisionCounters)
/// is. A decision is counted when it is made, whether or not the change
/// then goes in. Each field is sampled on its own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ScPortDecisionCounters {
    /// Writes of SC_Direct_Connect_Initiate_Enable.
    pub direct_initiate: ScPortKindCounters,
    /// Writes of SC_Direct_Connect_Accept_Enable.
    pub direct_accept: ScPortKindCounters,
    /// Writes of Command, whatever the value.
    pub command: ScPortKindCounters,
    /// Activations of what waits.
    pub activate: ScPortKindCounters,
    /// Writes to the operational certificate's File: its data, or its
    /// File_Size.
    pub operational_certificate: ScPortKindCounters,
    /// Writes to an issuer certificate's File, either slot.
    pub issuer_certificate: ScPortKindCounters,
    /// Saves that were to put a port's storage back in step with the
    /// values in effect after an activation was refused, and failed
    /// (design note §6.5). Until the next start the storage then holds
    /// the refused activation's values, which passed its checks and its
    /// `Activate` decision; each failure is also logged at warn.
    pub storage_rollback_failures: u64,
}

#[derive(Default)]
pub(crate) struct ScPortDecisions {
    rows: [[AtomicU64; 2]; 6],
    rollback_failures: AtomicU64,
}

impl ScPortDecisions {
    pub(crate) fn record(&self, kind: ScPortChangeKind, allowed: bool) {
        let row = match kind {
            ScPortChangeKind::DirectInitiate => 0,
            ScPortChangeKind::DirectAccept => 1,
            ScPortChangeKind::Command(_) => 2,
            ScPortChangeKind::Activate => 3,
            ScPortChangeKind::OperationalCertificate => 4,
            ScPortChangeKind::IssuerCertificate(_) => 5,
            // A kind added later is counted once it has a row here.
            _ => return,
        };
        saturating_add(&self.rows[row][usize::from(!allowed)]);
    }

    /// Count a roll-back save that failed.
    pub(crate) fn rollback_failed(&self) {
        saturating_add(&self.rollback_failures);
    }

    pub(crate) fn snapshot(&self) -> ScPortDecisionCounters {
        let [
            direct_initiate,
            direct_accept,
            command,
            activate,
            operational_certificate,
            issuer_certificate,
        ] = self.rows.each_ref().map(|row| {
            let [allow_total, deny_total] = row.each_ref().map(|n| n.load(Ordering::Relaxed));
            ScPortKindCounters {
                allow_total,
                deny_total,
            }
        });
        ScPortDecisionCounters {
            direct_initiate,
            direct_accept,
            command,
            activate,
            operational_certificate,
            issuer_certificate,
            storage_rollback_failures: self.rollback_failures.load(Ordering::Relaxed),
        }
    }
}

fn saturating_add(counter: &AtomicU64) {
    let _ = counter.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
        Some(n.saturating_add(1))
    });
}
