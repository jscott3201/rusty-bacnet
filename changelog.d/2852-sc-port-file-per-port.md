---
section: Added
---
- **Rust API:** `FileScPortPersistence`, the built-in storage of a BACnet/SC
  port's certificates, keeps one file per port, each with its own lock:
  `new` names the first port's file and refuses a second port, which needs
  `with_port(port, path)` (#2852).
