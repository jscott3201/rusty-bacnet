---
section: Migration notes
---
- **BACnet/SC session report (Rust API, #2871):** replace
  `ScTlsPeerInfo::protocol_version()` and `cipher_suite()` with
  `session().version()` and `session().cipher_suite()`; their `name()` gives
  the IANA name (`TLS_AES_256_GCM_SHA384`, where the old string was
  `TLS13_AES_256_GCM_SHA384`). Struct literals of `ScHubStatus`, `Pics` and
  `PicsConfig` add the new fields; `..PicsConfig::default()` covers `sc_tls`.
