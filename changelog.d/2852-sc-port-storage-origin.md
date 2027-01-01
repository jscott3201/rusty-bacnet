---
section: Added
---
- A BACnet/SC port's storage records whether an activation or the
  configuration gave its certificates, and its settings. An activated set
  wins over a changed configuration, with a warning at start, until the
  storage is cleared; one a start saved gives way to the configuration
  (#2852).
