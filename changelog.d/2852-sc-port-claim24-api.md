---
section: Changed
---
- **Breaking (Rust API):** `ProtocolRevision::HIGHEST_WITH_SECURE_CONNECT`,
  `check_data_link`, `RevisionError::SecureConnectPort`,
  `PicsConfig::check_claim` and `ScPortActivation::LinkNamesNoCertificates` are
  gone, with the refusal of revision 24 on BACnet/SC they served (#2852).
