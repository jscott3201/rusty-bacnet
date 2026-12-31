---
section: Migration notes
---
- **Restarts in a watch (Rust API, #3233):** `watch::hub::Snapshot` gains
  `restarted`. End a literal of it with `..Snapshot::default()`, and a pattern
  with `..`.
