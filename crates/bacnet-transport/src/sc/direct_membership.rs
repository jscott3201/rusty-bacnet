//! Node-switch identity ownership across accepted and initiated direct peers.
//!
//! Reservations protect both identities while Accept is in flight. No network
//! I/O runs under this lock. Only commit retires an incumbent; dropping an
//! uncommitted reservation is rollback. Generations never repeat in this process.
//!
//! **Same holder (#2954).** The Device UUID and VMAC are a peer's own claims,
//! so a claim on an established member's UUID is honoured only for the
//! [`Claim::holder`] that member has: the certificate principal its TLS
//! handshake verified. [`DirectMembership::reserve`] is the one place the
//! holders are compared. Accepted and dialled connections share this registry
//! and its VMAC routes, so the rule holds across both roles.
use super::direct_egress::{DirectEgress, DirectWrite};
use super::port_records::{DirectUp, ScPortRecorder};
use crate::port::ScPrincipal;
use crate::sc_frame::Vmac;
use bacnet_types::sync::MutexExt;
use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use tokio::sync::watch;

static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);
type Uuid = [u8; 16];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirectRole {
    // Accepted connections exist only with the sc-tls direct listener.
    #[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
    Accepted,
    Outbound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    DuplicateVmac,
    /// The claimed UUID belongs to an established member with another
    /// holder (#2954). On the wire it is the duplicate-VMAC refusal.
    OtherHolder,
    Resources,
    Busy,
}

/// What a connecting peer claims, and who it proved to be.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Claim {
    pub(crate) uuid: Uuid,
    pub(crate) vmac: Vmac,
    /// The leaf-certificate principal the TLS handshake verified: the same
    /// [`ScPrincipal`] request admission uses (#2936), so a renewed
    /// certificate is another holder. `None` only for a connection dialled
    /// through a custom factory, which proves nothing to this node: such
    /// connections are one holder among themselves, as before #2954, and
    /// never the holder of a certificate-bearing connection. A custom dial
    /// factory proves no identity, so `None` matches only `None`. An
    /// accepted connection always has a principal.
    pub(crate) holder: Option<ScPrincipal>,
}

impl Claim {
    /// A claim with no certificate evidence behind it: a custom dial's.
    #[cfg(test)]
    pub(crate) fn unverified(uuid: Uuid, vmac: Vmac) -> Self {
        Self {
            uuid,
            vmac,
            holder: None,
        }
    }
}

struct Entry {
    generation: u64,
    uuid: Uuid,
    vmac: Vmac,
    holder: Option<ScPrincipal>,
    role: DirectRole,
    retired: watch::Sender<bool>,
    route: Option<DirectEgress>,
    /// An accepted peer's TLS session (#2887), kept as long as the entry,
    /// so the list of them is bounded by the accepted-peer limit.
    #[cfg(feature = "sc-tls")]
    session: Option<DirectSession>,
    /// The port configuration the connection was made through, and its
    /// generation (#2852): `None` for a link of its own TLS.
    #[cfg(feature = "sc-tls")]
    trust: Option<crate::sc_tls::PortTrust>,
}

/// What a direct listener keeps about an accepted peer's TLS session: the
/// decoded report, of bounded size.
#[cfg(feature = "sc-tls")]
#[derive(Clone)]
pub(crate) struct DirectSession {
    pub(crate) peer_address: std::net::SocketAddr,
    /// The verified leaf certificate's principal: the holder of whatever
    /// this connection claims (#2954).
    pub(crate) principal: ScPrincipal,
    pub(crate) tls: Arc<crate::sc::ScTlsSession>,
    /// The port configuration the TLS accept ran on, when the listener
    /// accepts through one (#2852): the commit admits the connection only
    /// while it is still in effect.
    pub(crate) trust: Option<crate::sc_tls::PortTrust>,
}

#[cfg(all(test, feature = "sc-tls"))]
impl DirectSession {
    /// A session from `peer_address`, for tests that run the Connect
    /// exchange without a TLS handshake. Every such session has the one
    /// test principal.
    pub(crate) fn for_tests(peer_address: std::net::SocketAddr) -> Self {
        Self::for_tests_as(peer_address, ScPrincipal::from_leaf_sha256([0x5c; 32]))
    }

    /// [`for_tests`](Self::for_tests), as the holder `principal`.
    pub(crate) fn for_tests_as(peer_address: std::net::SocketAddr, principal: ScPrincipal) -> Self {
        use crate::sc::{
            ScCertificateAlgorithms, ScKeyExchangePolicy, ScPublicKeyAlgorithm,
            ScSignatureAlgorithm, ScTlsSession,
        };
        let leaf = ScCertificateAlgorithms::new(
            ScPublicKeyAlgorithm::EcP256,
            ScSignatureAlgorithm::EcdsaSha256,
        );
        let tls = ScTlsSession::for_tests(ScKeyExchangePolicy::PreferHybrid, None, leaf);
        Self {
            peer_address,
            principal,
            tls: Arc::new(tls),
            trust: None,
        }
    }
}

#[derive(Default)]
struct State {
    sealed: bool,
    established: HashMap<u64, Entry>,
    reserved: HashMap<u64, Entry>,
}

#[derive(Default)]
pub(crate) struct DirectMembership {
    state: Mutex<State>,
    /// The link's connection records (#2852), told of each member that is
    /// established and of its end, outside `state`; `None` for a listener
    /// that runs without a transport.
    records: Option<Arc<ScPortRecorder>>,
}

impl DirectMembership {
    /// A registry that tells `records` of its members.
    pub(crate) fn recording(records: Arc<ScPortRecorder>) -> Self {
        Self {
            state: Mutex::default(),
            records: Some(records),
        }
    }

    /// The listener sharing this registry holds at most `cap` connections
    /// at once: the records have room for each.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn accepts_up_to(&self, cap: usize) {
        if let Some(records) = &self.records {
            records.accepts_up_to(cap);
        }
    }

    /// Record a connection request the listener sharing this registry
    /// refused, or lost before its Connect exchange completed (#2852).
    #[cfg(feature = "sc-tls")]
    pub(crate) fn request_failed(
        &self,
        peer: std::net::SocketAddr,
        claimed: Option<(Vmac, [u8; 16])>,
        failure: super::failed_requests::RequestFailure,
    ) {
        if let Some(records) = &self.records {
            records.request_failed(super::failed_requests::FailedRequest {
                peer,
                claimed,
                failure,
            });
        }
    }

    /// Record that a dial of `uri` for the peer `dest` failed with `cause`.
    pub(crate) fn dial_failed(&self, dest: Vmac, uri: &str, cause: &super::ScDisconnectCause) {
        if let Some(records) = &self.records {
            records.direct_dial_failed(dest, uri, cause);
        }
    }

    /// Record the end, in order, of each of `generations`.
    fn ended(&self, generations: impl IntoIterator<Item = u64>) {
        if let Some(records) = &self.records {
            for generation in generations {
                records.direct_ended(generation, None);
            }
        }
    }

    /// Reserve `claim`'s UUID and VMAC for a connection that is about to
    /// be established.
    ///
    /// The holders are compared here and nowhere else. A reservation shuts
    /// out every other claim on its UUID or VMAC until it is committed or
    /// dropped, and only a commit adds an established entry, so the member
    /// a commit retires is one this call found to have the same holder (or
    /// none was there). A reservation retires nothing: a peer that stalls
    /// between its Connect-Request and the Accept delays other claims on
    /// its own two identities, for the connect wait at most, and leaves an
    /// incumbent in place.
    pub(crate) fn reserve(
        self: &Arc<Self>,
        claim: Claim,
        local_uuid: Uuid,
        local_vmac: Vmac,
        role: DirectRole,
        cap: usize,
    ) -> Result<Reservation, Refusal> {
        let Claim { uuid, vmac, holder } = claim;
        let mut state = self.state.locked();
        if state.sealed {
            return Err(Refusal::Resources);
        }
        if uuid == local_uuid
            || vmac == local_vmac
            || state
                .established
                .values()
                .chain(state.reserved.values())
                .any(|e| e.vmac == vmac && e.uuid != uuid)
        {
            return Err(Refusal::DuplicateVmac);
        }
        // Replacing a member by its UUID is for that member's holder alone
        // (#2954). Its VMAC under another UUID was refused just above,
        // whoever asks.
        if state
            .established
            .values()
            .any(|e| e.uuid == uuid && e.holder != holder)
        {
            return Err(Refusal::OtherHolder);
        }
        // A competing attempt for either identity waits by retrying a later
        // connection; bounded admission never queues unlimited reservations.
        if state
            .reserved
            .values()
            .any(|e| e.uuid == uuid || e.vmac == vmac)
        {
            return Err(Refusal::Busy);
        }
        // Count the union by UUID, including reservations replacing an entry
        // which can disappear before commit. Replacing the other role consumes
        // a new slot; that role's quota cannot subsidize this one.
        let mut peers = std::collections::HashSet::new();
        for e in state.established.values().chain(state.reserved.values()) {
            if e.role == role {
                peers.insert(e.uuid);
            }
        }
        peers.insert(uuid);
        if peers.len() > cap {
            return Err(Refusal::Resources);
        }
        let generation = NEXT_GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Refusal::Resources)?;
        let (retired, _) = watch::channel(false);
        state.reserved.insert(
            generation,
            Entry {
                generation,
                uuid,
                vmac,
                holder,
                role,
                retired,
                route: None,
                #[cfg(feature = "sc-tls")]
                session: None,
                #[cfg(feature = "sc-tls")]
                trust: None,
            },
        );
        Ok(Reservation {
            owner: Arc::clone(self),
            generation,
            dialled: None,
            #[cfg(feature = "sc-tls")]
            session: None,
            #[cfg(feature = "sc-tls")]
            trust: None,
        })
    }

    pub(crate) fn route(&self, vmac: &Vmac) -> Option<DirectEgress> {
        self.state
            .locked()
            .established
            .values()
            .find(|entry| &entry.vmac == vmac)
            .and_then(|entry| entry.route.clone())
    }
    /// Retire, without sealing, each established member its port no
    /// longer admits: made under a configuration an activation replaced,
    /// or for a role now off. An activation's reconnect (#2852); a member
    /// admitted since the swap stays, and one committed later is judged by
    /// its own admission. Takes the port's lock under this one, the
    /// order every caller keeps.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn retire_unadmitted(&self) {
        let mut state = self.state.locked();
        let mut retired = Vec::new();
        state.established.retain(|generation, entry| {
            let admitted = |trust: &crate::sc_tls::PortTrust| trust.admits(entry.role);
            let retire = !entry.trust.as_ref().is_none_or(admitted);
            if retire {
                entry.retired.send_replace(true);
                retired.push(*generation);
            }
            !retire
        });
        drop(state);
        self.ended(retired);
    }

    pub(crate) fn retire_all(&self) {
        let mut state = self.state.locked();
        state.sealed = true;
        let mut retired = Vec::new();
        for (generation, entry) in state.established.drain() {
            entry.retired.send_replace(true);
            retired.push(generation);
        }
        drop(state);
        self.ended(retired);
    }

    /// The VMAC, device UUID and TLS session of each established accepted
    /// peer, ordered by VMAC. Peers this node dialled are left out.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn accepted_sessions(&self) -> Vec<(Vmac, Uuid, DirectSession)> {
        let mut sessions: Vec<_> = self
            .state
            .locked()
            .established
            .values()
            .filter(|entry| entry.role == DirectRole::Accepted)
            .filter_map(|entry| Some((entry.vmac, entry.uuid, entry.session.clone()?)))
            .collect();
        sessions.sort_unstable_by_key(|(vmac, ..)| *vmac);
        sessions
    }

    #[cfg(test)]
    pub(crate) fn current_generations(&self) -> Vec<u64> {
        self.state
            .lock()
            .unwrap()
            .established
            .keys()
            .copied()
            .collect()
    }

    #[cfg(all(test, feature = "sc-tls"))]
    pub(crate) fn counts(&self) -> (usize, usize) {
        let state = self.state.lock().unwrap();
        (
            state
                .established
                .values()
                .filter(|e| e.role == DirectRole::Accepted)
                .count(),
            state.reserved.len(),
        )
    }
}

pub(crate) struct Reservation {
    owner: Arc<DirectMembership>,
    generation: u64,
    /// The URI this node dialled and the address it reached, for the
    /// connection's record; `None` for a connection it accepted.
    dialled: Option<(String, Option<std::net::SocketAddr>)>,
    /// Moved into the entry by the commit.
    #[cfg(feature = "sc-tls")]
    session: Option<DirectSession>,
    /// The port configuration the connection was made through, if any
    /// (#2852): checked by the commit.
    #[cfg(feature = "sc-tls")]
    trust: Option<crate::sc_tls::PortTrust>,
}

impl Reservation {
    /// Say that this node dialled the connection, at `uri`, and reached
    /// `address`, for its record (#2852).
    pub(crate) fn dialled(mut self, uri: &str, address: Option<std::net::SocketAddr>) -> Self {
        self.dialled = Some((uri.to_owned(), address));
        self
    }

    /// Keep `session` with the entry this reservation commits, and admit
    /// it by the port configuration its accept ran on.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn with_session(mut self, session: DirectSession) -> Self {
        self.trust = session.trust.clone();
        self.session = Some(session);
        self
    }

    /// Admit the connection by `trust`, the port configuration it was
    /// dialled through: only while that is in effect and its role is on.
    #[cfg(feature = "sc-tls")]
    pub(crate) fn under(mut self, trust: Option<crate::sc_tls::PortTrust>) -> Self {
        self.trust = trust;
        self
    }

    #[cfg(test)]
    pub(crate) fn commit(self) -> Arc<Membership> {
        self.commit_with_limits((1476, 1476), Duration::from_secs(1))
    }
    #[cfg_attr(not(feature = "sc-tls"), allow(unused_mut))]
    pub(crate) fn commit_with_limits(
        mut self,
        limits: (u16, u16),
        wait: Duration,
    ) -> Arc<Membership> {
        let mut state = self.owner.state.locked();
        let mut entry = state
            .reserved
            .remove(&self.generation)
            .expect("owned reservation");
        #[cfg(feature = "sc-tls")]
        {
            entry.session = self.session.take();
        }
        // Made through a port configuration an activation has replaced
        // since, or for a role it turned off (#2852): retired at once, as
        // after a seal, and it replaces nothing. Judged under this lock,
        // so an activation's reconnect retires whatever was admitted
        // before its swap.
        #[cfg(feature = "sc-tls")]
        let stale = (self.trust.as_ref()).is_some_and(|trust| !trust.admits(entry.role));
        #[cfg(feature = "sc-tls")]
        {
            entry.trust = self.trust.take();
        }
        #[cfg(not(feature = "sc-tls"))]
        let stale = false;
        if stale {
            tracing::debug!(
                vmac = ?entry.vmac,
                role = ?entry.role,
                "BACnet/SC direct connection closed at admission: made under a TLS \
                 configuration an activation replaced, or for a role now off"
            );
        }
        let previous = state
            .established
            .values()
            .find(|e| e.uuid == entry.uuid && !stale)
            .map(|e| e.generation);
        #[cfg(feature = "sc-tls")]
        let accepted_from = entry.session.as_ref().map(|session| session.peer_address);
        #[cfg(not(feature = "sc-tls"))]
        let accepted_from = None;
        let (uri, address) = match self.dialled.take() {
            Some((uri, address)) => (Some(uri), address),
            None => (None, accepted_from),
        };
        let up = DirectUp {
            generation: self.generation,
            uri,
            vmac: entry.vmac,
            uuid: entry.uuid,
            address,
        };
        if let Some(previous) = previous {
            let old = state.established.remove(&previous).unwrap();
            // `reserve` compared them, and nothing can have taken the UUID
            // since: see there.
            debug_assert!(old.holder == entry.holder, "a commit keeps the holder");
            old.retired.send_replace(true);
        }
        let member = Arc::new_cyclic(|weak| {
            let (egress, writes) = DirectEgress::new(weak.clone(), limits, wait);
            Membership {
                owner: Arc::clone(&self.owner),
                generation: self.generation,
                vmac: entry.vmac,
                retired: entry.retired.clone(),
                egress,
                writes: Mutex::new(Some(writes)),
            }
        });
        entry.route = Some(member.egress.clone());
        let sealed = state.sealed || stale;
        if sealed {
            member.retired.send_replace(true);
        } else {
            state.established.insert(self.generation, entry);
        }
        drop(state);
        // Recorded outside the registry's lock, which each frame takes. A
        // member retired in between (by a newer commit, or a stop) is
        // recorded as ended just below; its own failure can't land here,
        // since nothing holds the member until this returns it. Two
        // commits for one peer may record out of order: the recorder keeps
        // the later generation.
        self.owner.ended(previous);
        if let (false, Some(records)) = (sealed, &self.owner.records) {
            records.direct_established(up);
            if !member.is_current() {
                records.direct_ended(self.generation, None);
            }
        }
        member
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.owner.state.locked().reserved.remove(&self.generation);
    }
}

pub(crate) struct Membership {
    owner: Arc<DirectMembership>,
    pub(crate) generation: u64,
    // Read on the sc-tls direct intake and response paths.
    #[cfg_attr(not(feature = "sc-tls"), allow(dead_code))]
    pub(crate) vmac: Vmac,
    pub(crate) egress: DirectEgress,
    writes: Mutex<Option<tokio::sync::mpsc::Receiver<DirectWrite>>>,
    retired: watch::Sender<bool>,
}

impl Membership {
    pub(crate) fn take_writes(&self) -> tokio::sync::mpsc::Receiver<DirectWrite> {
        self.writes.locked().take().expect("one socket writer")
    }
    pub(crate) fn retirement(&self) -> watch::Receiver<bool> {
        self.retired.subscribe()
    }
    pub(crate) fn is_current(&self) -> bool {
        self.with_current(|| ()).is_some()
    }
    // Admission and replacement have one linearization point. The callback
    // must be synchronous, bounded and must not re-enter this registry.
    pub(crate) fn with_current<T>(&self, f: impl FnOnce() -> T) -> Option<T> {
        let state = self.owner.state.locked();
        state.established.contains_key(&self.generation).then(f)
    }
    pub(crate) fn retire(&self) {
        let removed = (self.owner.state.locked().established)
            .remove(&self.generation)
            .is_some();
        self.retired.send_replace(true);
        if removed {
            self.owner.ended([self.generation]);
        }
    }

    /// Retire a member whose connection failed: its record ends with
    /// `cause`, unless it has ended already (#2852).
    pub(crate) fn lost(&self, cause: &super::ScDisconnectCause) {
        if let Some(records) = &self.owner.records {
            records.direct_ended(self.generation, Some(cause));
        }
        self.retire();
    }
}
impl Drop for Membership {
    fn drop(&mut self) {
        self.retire();
    }
}

pub(crate) fn disconnect_request() -> crate::sc_frame::ScMessage {
    crate::sc_frame::ScMessage {
        function: crate::sc_frame::ScFunction::DisconnectRequest,
        message_id: 0,
        originating_vmac: None,
        destination_vmac: None,
        dest_options: Vec::new(),
        data_options: Vec::new(),
        payload: bytes::Bytes::new(),
    }
}

/// Encodes a bare connection-control BVLC: no VMACs, Data Options or payload,
/// the shape AB.2.12 to AB.2.15 give Disconnect and Heartbeat messages.
pub(crate) fn bare_control(
    function: crate::sc_frame::ScFunction,
    message_id: u16,
) -> bytes::BytesMut {
    let mut bytes = bytes::BytesMut::new();
    crate::sc_frame::encode_sc_message(
        &mut bytes,
        &crate::sc_frame::ScMessage {
            function,
            message_id,
            ..disconnect_request()
        },
    );
    bytes
}

#[cfg(test)]
#[path = "direct_same_holder_tests.rs"]
mod direct_same_holder_tests;
