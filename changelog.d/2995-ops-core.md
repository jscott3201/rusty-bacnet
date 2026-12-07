---
section: Added
---
- **`bacnet-ops-core` (Rust API):** the frame decode, value formatter, value
  grammar, labels and quoting of `bacnet-ops` are a crate of their own with
  no client or Tokio underneath, which builds for WebAssembly; `bacnet-ops`
  re-exports them, so their public paths stay (#2995).
