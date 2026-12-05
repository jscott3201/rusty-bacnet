---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::sc_report::ScTlsReport` gains
  `peer_chain_limit` and `peer_signature_scheme`, the latter by IANA name,
  its code point when unnamed, or `not-observed` on a resumed session
  (#2902, #2904).
