---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::client::ListRead` is
  `#[non_exhaustive]` and has a `decoded` field: false when an Object_List
  held a value that isn't an object identifier or, read by index, gave one
  object twice, so the list may miss objects (#3130).
