---
section: Added
---
- **Rust API:** `bacnet_endpoint::Node::builder(link)` builds a node over any link spec: `device(identity)` serves a
  Device and can ask, `silent_client()` only asks. `Node` is the endpoint session's new name, with
  `EndpointSession` kept as an alias for now (#2617).
