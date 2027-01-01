---
section: Changed
---
- **Breaking (Rust API):** `ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT`,
  `ProtocolRevision::check_data_link`, `RevisionError::SecureConnectPort`
  and `PicsConfig::check_claim` are gone, with the refusal of revision 24 on
  BACnet/SC they served (#2852).
