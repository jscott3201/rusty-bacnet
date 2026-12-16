---
section: Added
---
- `ServerPolicy::decides_sc_port_changes` says whether a policy decides
  BACnet/SC port changes (default `true`; `FnPolicy` only with a closure for
  them). When `false` the server refuses them unasked, and its PICS says so
  (#2852).
