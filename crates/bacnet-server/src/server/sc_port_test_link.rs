//! The mock link of the BACnet/SC port tests (#2852): a [`Link`] that
//! takes, checks, prepares and restores what a test tells it to, and notes
//! each call with the database guards held at the time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use bacnet_types::sc_port::{
    ScPortCertificatePems, ScPortChanges, ScPortReconnect, ScPortRefusal, ScPortRestore,
    ScPortSettings, ScPortStatus, ScPortSwap,
};

use super::store::Guards;

/// A link that takes changes and counts the activations it makes.
#[derive(Default)]
pub(super) struct Link {
    pub(super) refuse: AtomicBool,
    /// Set, the link refuses a prepared swap, as one started again since.
    pub(super) refuse_swap: Arc<AtomicBool>,
    pub(super) activated: Arc<AtomicUsize>,
    /// How often a link swapped has reconnected.
    pub(super) reconnected: Arc<AtomicUsize>,
    /// Set, the link takes no changes.
    pub(super) fixed: AtomicBool,
    /// Set, its check panics.
    pub(super) panics: AtomicBool,
    /// What it was last asked to check or to prepare.
    pub(super) asked: std::sync::Mutex<Option<ScPortChanges>>,
    /// Whether each check, preparation and swap found the database free.
    pub(super) guards: Guards,
    /// Set, the link checks the certificates that wait as a real link
    /// does: with its TLS library, over the configuration it runs on.
    #[cfg(feature = "sc-tls")]
    pub(super) tls: std::sync::OnceLock<bacnet_transport::sc_tls::ScNodeTlsConfig>,
    /// The certificates it says it was built with; none until set.
    pub(super) built_with: std::sync::OnceLock<ScPortCertificatePems>,
    /// How often a start had it build on a stored set.
    pub(super) restores: AtomicUsize,
    /// Set, a start's restore is refused with this.
    pub(super) refuse_restore: std::sync::Mutex<Option<ScPortRefusal>>,
    /// Set, a start's restore reports this as its date's refusal.
    pub(super) expired: std::sync::Mutex<Option<ScPortRefusal>>,
    /// Set, its key signs no request, on the link or for a prepared swap.
    pub(super) no_request: Arc<AtomicBool>,
    /// Set, the link makes no connection again once one is lost.
    pub(super) stays_down: AtomicBool,
    /// Set, its heartbeat interval is no whole number of seconds.
    pub(super) split_second: AtomicBool,
    /// Set, it was built to accept direct connections and not to initiate
    /// them.
    pub(super) only_accepts: AtomicBool,
}

/// The signing request of [`Link`], around `body`, or its refusal.
fn signed(refused: bool, body: &str) -> Result<Vec<u8>, ScPortRefusal> {
    match refused {
        true => Err(ScPortRefusal::unfit("a secp256k1 key signs no request")),
        false => Ok(format!(
            "-----BEGIN CERTIFICATE REQUEST-----\n{body}\n-----END CERTIFICATE REQUEST-----\n"
        )
        .into_bytes()),
    }
}

impl ScPortStatus for Link {
    fn hub_connector_state(&self) -> bacnet_types::enums::ScHubConnectorState {
        bacnet_types::enums::ScHubConnectorState::CONNECTED_TO_PRIMARY
    }
    fn vmac(&self) -> Option<[u8; 6]> {
        None
    }
    fn settings(&self) -> Option<ScPortSettings> {
        let mut settings = ScPortSettings::default();
        settings.direct_initiate = !self.only_accepts.load(Ordering::SeqCst);
        settings.direct_accept_uris = Some(vec!["wss://node.example:4443".into()]);
        settings.reconnects = !self.stays_down.load(Ordering::SeqCst);
        if self.split_second.load(Ordering::SeqCst) {
            settings.heartbeat = Duration::from_millis(30_500);
        }
        Some(settings)
    }
    fn can_change(&self) -> bool {
        !self.fixed.load(Ordering::SeqCst)
    }
    fn check(&self, changes: &ScPortChanges) -> Result<(), ScPortRefusal> {
        assert!(
            !self.panics.load(Ordering::SeqCst),
            "the link's check panics"
        );
        self.guards.note("check");
        *self.asked.lock().unwrap() = Some(changes.clone());
        #[cfg(feature = "sc-tls")]
        if let Some(tls) = self.tls.get() {
            return tls.check_port_changes(changes, true);
        }
        match self.refuse.load(Ordering::SeqCst) {
            true => Err(ScPortRefusal::not_changeable()),
            false => Ok(()),
        }
    }
    fn prepare(&self, changes: &ScPortChanges) -> Result<Box<dyn ScPortSwap>, ScPortRefusal> {
        self.guards.note("prepare");
        *self.asked.lock().unwrap() = Some(changes.clone());
        // A real link builds what it would run on through its TLS library.
        #[cfg(feature = "sc-tls")]
        if let Some(tls) = self.tls.get() {
            tls.prepare_port_changes(changes, true)?;
        }
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ScPortRefusal::not_changeable());
        }
        Ok(self.swap())
    }
    fn certificates(&self) -> Result<ScPortCertificatePems, ScPortRefusal> {
        let none = || ScPortRefusal::unfit("the link names no certificates it runs");
        self.built_with.get().cloned().ok_or_else(none)
    }
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        self.guards.note("request");
        signed(self.no_request.load(Ordering::SeqCst), "U3RhcnQ")
    }
    fn restore(&self, stored: &ScPortChanges) -> Result<ScPortRestore, ScPortRefusal> {
        self.guards.note("restore");
        self.restores.fetch_add(1, Ordering::SeqCst);
        *self.asked.lock().unwrap() = Some(stored.clone());
        // A real link builds through its TLS library's start verdict.
        #[cfg(feature = "sc-tls")]
        let dated = match self.tls.get() {
            Some(tls) => tls.restore_port_certificates(stored, true)?.1,
            None => None,
        };
        #[cfg(not(feature = "sc-tls"))]
        let dated = None;
        if let Some(refusal) = self.refuse_restore.lock().unwrap().clone() {
            return Err(refusal);
        }
        let dated = dated.or_else(|| self.expired.lock().unwrap().clone());
        Ok(ScPortRestore::new(self.swap(), dated))
    }
}

impl Link {
    /// What it would swap in.
    fn swap(&self) -> Box<dyn ScPortSwap> {
        Box::new(Swap {
            refuse: Arc::clone(&self.refuse_swap),
            activated: Arc::clone(&self.activated),
            reconnected: Arc::clone(&self.reconnected),
            guards: self.guards.clone(),
            no_request: Arc::clone(&self.no_request),
        })
    }
}

/// What [`Link`] prepared.
struct Swap {
    refuse: Arc<AtomicBool>,
    activated: Arc<AtomicUsize>,
    reconnected: Arc<AtomicUsize>,
    guards: Guards,
    no_request: Arc<AtomicBool>,
}

impl ScPortSwap for Swap {
    fn signing_request(&self) -> Result<Vec<u8>, ScPortRefusal> {
        self.guards.note("renewed request");
        signed(self.no_request.load(Ordering::SeqCst), "UmVuZXdlZA")
    }
    fn swap(self: Box<Self>) -> Result<ScPortReconnect, ScPortRefusal> {
        self.guards.note("swap");
        if self.refuse.load(Ordering::SeqCst) {
            return Err(ScPortRefusal::not_changeable());
        }
        self.activated.fetch_add(1, Ordering::SeqCst);
        let reconnected = self.reconnected;
        Ok(ScPortReconnect::new(move || {
            reconnected.fetch_add(1, Ordering::SeqCst);
        }))
    }
}
