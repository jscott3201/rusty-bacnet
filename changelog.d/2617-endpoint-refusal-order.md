---
section: Changed
---
- **Rust API:** an endpoint builder with two faults now reports the node's settings (queue, requests) first, then
  source Audit bindings, then the link's own checks, and a BACnet/SC link's refusal reads "BACnet/SC link: …"
  where it read "SC endpoint builder: …" (#2617).
