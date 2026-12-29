---
section: Migration notes
---
- **Watch reasons (Rust API, #3234):** `watch::Why::Replaced { found, .. }`
  holds an `Option<u32>`. Match `Some(found)` where the instance is needed,
  and say "another device" for `None`. In Python, `why.found` can be `None`
  for `"replaced"`; it was already optional.
