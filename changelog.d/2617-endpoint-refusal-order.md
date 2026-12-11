---
section: Changed
---
- **Rust API:** a node's build with two faults reports the node's settings (queue, requests) first, then source
  Audit bindings, then the link's own checks, and a BACnet/SC link's refusal reads "BACnet/SC link: …" where the
  SC endpoint builder's read "SC endpoint builder: …" (#2617).
