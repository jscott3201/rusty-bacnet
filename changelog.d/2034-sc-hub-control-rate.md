---
section: Changed
---
- **Breaking (wire):** A BACnet/SC hub limits the network-layer messages each
  client certificate may have relayed, with the transports' limit and default
  (256 then 32 a second), so traffic it used to relay can be dropped; drops are
  silent and counted in `control_rate_drops` (#2034).
