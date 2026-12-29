//! Actual multiport activity belongs to the admitted native session.
use super::application::Slot;
use super::config::{PortConfig, RouterSettings};
use super::counters::Snapshot;
use super::lifecycle::Session;
use super::records::{PyRouterPortInfo, PyRouterRoute};
use bacnet_network::router::{BACnetRouter, RouterPort, RouterStopError};
use bacnet_network::router_table::Reachability;
use bacnet_types::error::Error;

pub(super) struct NativeSession {
    configs: Vec<PortConfig>,
    /// Whether each start parks an application port.
    application: bool,
    /// The router's own options, applied at each start (#2725).
    settings: RouterSettings,
    pub router: Option<BACnetRouter>,
    /// The application port this start made, until a stack takes it.
    pub slot: Slot,
}

impl NativeSession {
    #[cfg(test)]
    pub(super) fn from_started(router: BACnetRouter) -> Self {
        Self {
            configs: Vec::new(),
            application: false,
            settings: RouterSettings::default(),
            router: Some(router),
            slot: Slot::default(),
        }
    }
    pub fn new(configs: Vec<PortConfig>, application: bool, settings: RouterSettings) -> Self {
        Self {
            configs,
            application,
            settings,
            router: None,
            slot: Slot::default(),
        }
    }
    pub fn ports(&self) -> Vec<PyRouterPortInfo> {
        self.router
            .as_ref()
            .unwrap()
            .ports()
            .iter()
            .map(|port| PyRouterPortInfo {
                index: port.index(),
                network_number: port.network_number(),
                mac: port.local_mac().to_vec(),
            })
            .collect()
    }
    /// The engine's counts and the wire-control decisions now (#2725).
    pub fn counters(&self) -> Snapshot {
        Snapshot::of(self.router.as_ref().unwrap())
    }
    pub fn routes(&self) -> Vec<PyRouterRoute> {
        let router = self.router.as_ref().unwrap();
        let table = router.table();
        let now = router.now();
        // Only owned Rust data crosses this lock boundary; Python conversion
        // happens after both this table guard and lifecycle admission are gone.
        table
            .routes()
            .map(|(network_number, route)| PyRouterRoute {
                network_number,
                port_index: route.port().0,
                direct: route.is_direct(),
                next_hop: (!route.is_direct()).then(|| route.next_hop().as_slice().to_vec()),
                reachability: match table.effective_reachability(network_number, now).unwrap() {
                    Reachability::Reachable => "reachable",
                    Reachability::Busy => "busy",
                    Reachability::Unreachable => "unreachable",
                },
            })
            .collect()
    }
}

impl Session for NativeSession {
    type StartError = Error;
    type StopError = RouterStopError;
    async fn start(&mut self) -> Result<(), Error> {
        let ports = self
            .configs
            .iter()
            .map(|config| {
                RouterPort::new(config.transport(), config.network_number).isolated(config.isolated)
            })
            .collect();
        let started = BACnetRouter::start(ports, self.settings.router_options()).await?;
        // The network-control receiver stays internal: none was asked for.
        let (router, slot) = Slot::park(self.application, started);
        self.router = Some(router);
        self.slot = slot;
        Ok(())
    }
    async fn stop(&mut self) -> Result<(), RouterStopError> {
        let stopped = self.router.as_mut().unwrap().stop().await;
        // A port no stack took ends with this start.
        self.slot = Slot::default();
        stopped
    }
}
