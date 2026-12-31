---
section: Migration notes
---
- **SC policy defaults (Python API, #2930):** `key_exchange`, `peer_chain_limit`, `hub_name_check` and `authentication` on `BACnetClient.sc` and `BACnetServer.sc` no longer take `None`: leave them out for the same defaults, `"prefer-hybrid"`, `4`, `"required"` and `"any-supported"`.
