---
section: Changed
---
- **Breaking (Rust API):** `ScTlsPeerInfo` loses the `protocol_version()` and
  `cipher_suite()` strings for a typed `session()`; `ScHubStatus`, `Pics` and
  `PicsConfig` gain fields; `ScLinkTls` is read through methods;
  `BACnetServer::generate_pics` returns a `Result` (#2871).
