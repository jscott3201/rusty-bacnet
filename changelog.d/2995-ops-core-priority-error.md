---
section: Changed
---
- **Breaking (Rust API):** `bacnet_ops::Priority::new`, its `FromStr` and
  `TryFrom<u8>`, and `write::one_priority` fail with the new
  `error::ParseError` instead of `OpsError`. The text is the same, and
  `OpsError` takes one with `?` as its `Parse` (#2995).
