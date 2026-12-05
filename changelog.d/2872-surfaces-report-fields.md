---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::sc_report::ScTlsReport` and
  `ScLinkReport` gain `authentication_policy` and
  `authentication_policy_note`, which the JSON of `sc-check --connect`, MCP
  and Python gains too. `ScTlsAlgorithms` reports its
  `authentication_policy()` (#2872).
