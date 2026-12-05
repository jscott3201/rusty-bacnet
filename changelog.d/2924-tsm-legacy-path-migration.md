---
section: Migration notes
---
- **Client TSM (Rust API, #2924):** code that built a `Tsm` or took invoke
  IDs from it sends requests through `BACnetClient` instead, which leases
  each invoke ID from the node's coordinator. IDs are unique across all
  peers, no longer per destination.
