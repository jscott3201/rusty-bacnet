---
section: Changed
---
- **Breaking (Rust API):** on a router's application port, `NodeBuilder::source_audit_device_binding` and an Audit
  recipient that is a link address are refused, since neither names one station there. Name the recipient's Device
  and bind it with `source_audit_routed_device_binding` (#3191).
