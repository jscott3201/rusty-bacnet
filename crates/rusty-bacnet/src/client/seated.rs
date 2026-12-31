//! `node.client` (#2617): a `BACnetClient` on a node's link. It is the
//! standalone class, running on the node's full client, so every method
//! works the same; only its lifetime differs. The node starts and stops it.

use super::*;

impl BACnetClient {
    /// An empty client for a node on a `transport` link (`"bip"`, `"ipv6"`,
    /// `"sc"`, `"mstp"` or `"router"`), which takes the addresses that
    /// link's standalone client takes. The node fills it with its full
    /// client at each start ([`state::ClientState::seat`]). A standalone
    /// client's keywords have no use here; they keep their defaults.
    pub(crate) fn for_node(transport: &'static str) -> Self {
        Self {
            inner: Arc::new(state::ClientState::for_node()),
            table_reads: Default::default(),
            transport_type: transport,
            link: None,
            device_instance: None,
            apdu_timeout_ms: 0,
            min_request_interval_ms: 0,
            write_policy: bacnet_ops::WritePolicy::default(),
            resolve_scope: bacnet_ops::ResolveScope::Local,
            watch_settings: bacnet_ops::WatchSettings::default(),
            // The node's config set its client's (#2721).
            accept_complex_ack_for_simple_services: false,
        }
    }

    /// The state the node keeps, to fill this client and close it.
    pub(crate) fn state(&self) -> ClientInner {
        Arc::clone(&self.inner)
    }
}
