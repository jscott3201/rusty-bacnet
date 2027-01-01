---
section: Migration notes
---
- **Revision 24 on BACnet/SC (Rust API, #2852):** drop calls to
  `ProtocolRevision::check_data_link` and `PicsConfig::check_claim`, and uses
  of `HIGHEST_WITH_SECURE_CONNECT` and `RevisionError::SecureConnectPort`; the
  start makes the checks. To claim 24, give the server builder
  `sc_port_persistence` and `on_reinitialize`, and the link `reconnect`.
