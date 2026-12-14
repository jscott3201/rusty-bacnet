---
section: Added
---
- A server from `ScServerBuilder` puts its BACnet/SC port's stored
  certificates in force before its first hub connection and, with
  reconnects on, takes certificate changes: one whose issuers would
  refuse a hub the running trust accepted is refused, and the hub link
  is redialled after the reply (#2852).
