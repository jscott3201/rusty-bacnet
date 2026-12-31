---
section: Security
---
- One answer from a routed host could keep a B/IPv6 node from starting, as a
  VMAC collision. A start now counts only a source on the link (a filter, not
  proof against a forged source), and probes a Device instance's VMAC once
  more before it refuses (#2971).
