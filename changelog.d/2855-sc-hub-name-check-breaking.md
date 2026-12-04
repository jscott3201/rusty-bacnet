---
section: Changed
---
- **Breaking (Rust API):** `ScInspectedCertificate` gains `spki_sha256`,
  the key pin of each certificate, and is now `#[non_exhaustive]`;
  `bacnet_ops::sc_report::ScTlsReport` gains `peer_name` and `key_pin`
  (#2855).
