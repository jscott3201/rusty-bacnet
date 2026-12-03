---
section: Changed
---
- **Breaking (Rust API):** `ScTlsPeerInfo` loses the `protocol_version()` and
  `cipher_suite()` strings for a typed `session()`; `ScHubStatus` gains
  `hybrid_sessions` and `classical_sessions`; `Pics` and `PicsConfig` gain
  `sc_tls` (#2871).
