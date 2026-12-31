---
section: Migration notes
---
- **Object_List reads (Rust API, #3130):** `bacnet_ops::client::ListRead` is
  `#[non_exhaustive]`: match its fields with `..`, and take one from a read
  rather than build it.
