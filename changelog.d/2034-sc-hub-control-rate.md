---
section: Added
---
- **Wire:** A BACnet/SC hub limits the network-layer messages each registered
  client may have relayed, with the transports' control-message limit and
  default (256 then 32 a second), set by `ScHubTlsConfig::with_control_rate_limit`;
  drops are silent and counted in `control_rate_drops` (#2034).
