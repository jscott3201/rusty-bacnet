---
section: Added
---
- An endpoint node over a BACnet/SC hub link puts its port's stored
  certificates in force before its first connection, reading the store
  from the server builder it is given (`sc_port_store`); `ScHubDialer`
  dials through the port's TLS configuration (#2852).
