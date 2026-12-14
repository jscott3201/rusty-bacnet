---
section: Added
---
- A server from `ScServerBuilder` puts its BACnet/SC port's stored
  certificates in force before its first hub connection and, with
  reconnects on, takes certificate changes: the hub's chain is checked
  under the new issuers, and the hub connection is made again after the
  reply (#2852).
