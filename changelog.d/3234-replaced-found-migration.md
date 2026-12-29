---
section: Migration notes
---
- **Watch bindings and reasons (Rust API, #3234):** a `match` on
  `watch::Binding` needs an arm for `Exactly { address, instance }`.
  `watch::Why::Replaced { found, .. }` holds an `Option<u32>`: match
  `Some(found)` where the instance is needed, and say "another device" for
  `None`. In Python, `why.found` can be `None` for `"replaced"`; it was
  already optional.
