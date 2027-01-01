use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use tokio::sync::{Mutex, Notify};

use super::heartbeat::HubHeartbeat;
use super::{DeviceUuid, WsSink};

/// Per-client state tracked by the hub.
pub(super) struct HubClient {
    pub(super) sink: Arc<Mutex<WsSink>>,
    pub(super) closed: Arc<AtomicBool>,
    pub(super) close_notify: Arc<Notify>,
    pub(super) device_uuid: DeviceUuid,
    pub(super) max_bvlc: u16,
    pub(super) max_npdu: u16,
    pub(super) last_activity: Arc<AtomicU64>,
    pub(super) heartbeat: HubHeartbeat,
    /// The TLS session report and its place in the hub's counts (#2871);
    /// `None` only for a connection a test made without TLS.
    pub(super) session: Option<super::sessions::RegisteredSession>,
    /// The client's place in the hub's Network Port records (#2852),
    /// ended when the registry drops the client; `None` only for a client
    /// a test put in the registry by hand.
    pub(super) record: Option<super::port_records::ConnectionRecord>,
}

impl HubClient {
    pub(super) fn new(
        sink: Arc<Mutex<WsSink>>,
        closed: Arc<AtomicBool>,
        close_notify: Arc<Notify>,
        device_uuid: DeviceUuid,
        max_bvlc: u16,
        max_npdu: u16,
        last_activity: Arc<AtomicU64>,
    ) -> Self {
        Self {
            sink,
            closed,
            close_notify,
            device_uuid,
            max_bvlc,
            max_npdu,
            last_activity,
            heartbeat: HubHeartbeat::default(),
            session: None,
            record: None,
        }
    }
}

/// One started Hub's registration and diagnostic lifetime.
#[derive(Default)]
pub(super) struct ClientRegistry {
    entries: Mutex<std::collections::HashMap<super::Vmac, HubClient>>,
    pub(super) outcomes: super::outcomes::OutcomeCounters,
    /// Registered sessions by key-exchange kind, kept by the entries.
    pub(super) sessions: Arc<super::sessions::SessionCounts>,
    /// The hub-wide throttle on warnings for relays that failed or timed
    /// out (#1950): a client that stops reading would otherwise set one off
    /// for every frame relayed to it.
    pub(super) relay_warning: crate::warn_throttle::WarnThrottle,
    /// Network-layer message budgets by client certificate (#2034).
    pub(super) control_rate: super::control_rate::HubControlRate,
    /// The records the hub keeps for a Network Port (#2852).
    pub(super) port: Arc<super::port_records::HubPortRecorder>,
}

impl ClientRegistry {
    /// An empty registry whose relay charges under `control_rate`, keeping
    /// budgets for at most `certificates` certificates.
    pub(super) fn new(control_rate: crate::sc::ScControlRateLimit, certificates: usize) -> Self {
        Self {
            control_rate: super::control_rate::HubControlRate::new(control_rate, certificates),
            ..Self::default()
        }
    }

    pub(super) async fn lock(
        &self,
    ) -> tokio::sync::MutexGuard<'_, std::collections::HashMap<super::Vmac, HubClient>> {
        self.entries.lock().await
    }
}
