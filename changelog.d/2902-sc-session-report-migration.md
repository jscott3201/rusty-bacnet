---
section: Migration notes
---
- **BACnet/SC session report (Rust API, #2902, #2904):** `ScTlsReport`
  stays exhaustive, so a struct literal of it needs `peer_chain_limit` (a
  count of certificates) and `peer_signature_scheme` (a scheme name, or
  `bacnet_ops::sc_report::NOT_OBSERVED`). Reports built with
  `ScTlsReport::of` need no change.
