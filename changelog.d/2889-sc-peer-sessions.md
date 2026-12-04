---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::sc_report::hub_sessions` and
  `ScHubSessionReport` are now `peer_sessions` and `ScPeerSessionReport`,
  names that fit a direct listener's sessions as well as a hub's (#2889).
