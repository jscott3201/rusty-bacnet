---
section: Changed
---
- **Breaking (Rust API):** the router core's `Discard::SourceTooLong` is now
  `Discard::LinkSourceLength`, as it also covers an empty link source (#2851).
