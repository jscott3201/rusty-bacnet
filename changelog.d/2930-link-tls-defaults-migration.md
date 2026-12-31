---
section: Migration notes
---
- **SC defaults (Python API, #2930):** on `BACnetClient.sc` and `BACnetServer.sc`, `key_exchange`, `peer_chain_limit`, `hub_name_check`, `authentication`, `heartbeat_interval_ms` and `heartbeat_timeout_ms` no longer take `None`: leave them out for the same defaults, `"prefer-hybrid"`, `4`, `"required"`, `"any-supported"`, `30000` and `60000`.
