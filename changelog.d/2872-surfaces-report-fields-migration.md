---
section: Migration notes
---
- **BACnet/SC reports (Rust API, #2872):** code that builds
  `bacnet_ops::sc_report::ScTlsReport` or `ScLinkReport` with a struct
  literal adds `authentication_policy` and `authentication_policy_note`.
  A parser that rejects unknown keys in the `tls` object of `sc-check
  --connect`, MCP `transport_security` or Python's `tls` dict allows the
  same two.
