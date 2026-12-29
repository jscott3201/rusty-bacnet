---
section: Changed
---
- **Breaking (Rust API):** `NodeBuilder::source_audit_device_binding` is refused at build on a router's application
  port, where a link address names no one station. `source_audit_routed_device_binding` binds the Device there
  (#3191).
