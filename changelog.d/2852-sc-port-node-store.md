---
section: Added
---
- An endpoint node over a BACnet/SC hub link puts its port's stored
  certificates in force before its first dial, reading the store from its
  server builder, whatever the endpoint's features. `ScHubDialer` dials
  through the port's TLS configuration; each clone gets its own (#2852).
