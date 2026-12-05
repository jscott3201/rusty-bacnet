---
section: Fixed
---
- `Router::originate` refuses a DADR longer than 18 octets with
  `OriginateError::Unwritable` before it reads the routing table. Onto a
  directly attached network such a request was accepted and sent as a
  unicast to no node (#2851).
