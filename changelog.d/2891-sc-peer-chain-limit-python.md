---
section: Added
---
- **Python API:** `peer_chain_limit=` on `ScHub` and `sc_peer_chain_limit=` on
  `ScEndpoint`, `BACnetClient` and `BACnetServer` (SC only; `None` is 4) set
  the peer chain limit, and `ScHub.status()` outcomes gain
  `peer_chain_refusals` (#2891).
