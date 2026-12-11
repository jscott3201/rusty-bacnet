---
section: Removed
---
- **Breaking (Rust API):** `BipEndpointBuilder`, `ScEndpointBuilder`, `MstpEndpointBuilder`, `EndpointSession`,
  `SessionRole`, `SessionConfig` and the session's `with_*` setters are removed: `Node::builder(link)` is the one
  way to make a node (#2617).
