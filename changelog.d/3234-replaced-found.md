---
section: Changed
---
- **Breaking (Rust API):** `watch::Binding` has a third variant, `Exactly`,
  and `watch::Why::Replaced::found` is an `Option<u32>`: `None` when another
  device answers at a watched address and doesn't say which it is (#3234).
