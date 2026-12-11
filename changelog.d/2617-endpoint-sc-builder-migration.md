---
section: Migration notes
---
- **BACnet/SC endpoint builder (Rust API, #2617):** `ScEndpointBuilder::new(vmac, uuid)...connect_hub_session(hubs)`
  is `Node::builder(ScHubLink::new(hubs, vmac, uuid))...build().await`, and `build_hub_session(ws)` and
  `build_loopback_session(ws)` are `Node::builder(ScSocketLink::new(ws, vmac, uuid))`. `heartbeat(ms, ms)` is the
  link's `heartbeat` with two `Duration`s; `reconnect` moves to the link too.
