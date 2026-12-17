---
section: Migration notes
---
- **Write safety (Rust API, #3117):** `bacnet_tool::safety::Planned` has a
  `person_only` field, why the write is for a person only; a struct literal
  sets it, `None` for an ordinary write.
