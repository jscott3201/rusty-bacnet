---
section: Added
---
- **Rust API:** `bacnet_endpoint::Node::builder(link)` makes a node over any
  link: `device(identity)` gives a full client and a full server on that one
  link, `silent_client()` a client that serves no Device. It replaces the
  endpoint builders (#2617).
