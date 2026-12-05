---
section: Added
---
- **Rust API:** `bacnet_ops::sc_report` is the one decoded presentation of a
  BACnet/SC TLS session (`ScTlsReport`, `ScLinkReport`, `key_exchange_hint`),
  each with `authentication_policy` and a note, as
  `ScTlsAlgorithms::authentication_policy()` has; `Client::sc_link()` reads
  the link (#2871, #2872).
