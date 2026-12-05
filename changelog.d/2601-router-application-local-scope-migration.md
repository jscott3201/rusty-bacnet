---
section: Migration notes
---
- **Router application local scope (Rust API, #2601):** `TransportPort` has a
  new method, `attached_networks`, naming a transport's local networks; a
  wrapper must forward it.
