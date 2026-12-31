---
section: Added
---
- **Rust API:** `BACnetServer::sc_port(instance)` lets the application stage,
  validate and activate changes to its own BACnet/SC ports, with no policy
  asked; `sc_port_activation()` says whether changes go into effect, and if
  not why (#2852).
