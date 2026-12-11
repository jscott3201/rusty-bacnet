---
section: Added
---
- **Rust API:** `bacnet_endpoint::Node::builder(link)` builds a node over any link spec: `device(identity)` serves a
  Device and can ask, `silent_client()` only asks. `Node` is the endpoint session's new name (#2617).
