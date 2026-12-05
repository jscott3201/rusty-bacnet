---
section: Migration notes
---
- **BACnet/SC reports (#2872):** a struct literal of
  `bacnet_ops::sc_report::ScTlsReport` or `ScLinkReport` adds
  `authentication_policy` and `authentication_policy_note`. A parser that
  rejects unknown keys allows those two in every `tls` object, at the link
  level of MCP `transport_security` and in Python `ScHub.status()`, plus
  `connection.authentication_policy` in `sc-check --connect` JSON and
  `outcomes.authentication_refusals` in `ScHub.status()`.
