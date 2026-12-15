---
section: Changed
---
- **Breaking (Rust API):** `FileScPortPersistence` keeps one file per
  port, each with its own lock: `with_port` names a further port's file,
  and `new`'s file refuses a second port instead of replacing the first
  port's state (#2852).
