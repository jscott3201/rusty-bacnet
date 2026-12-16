---
section: Changed
---
- **Breaking (Rust API):** `ScPortPersistence::save` returns an
  `ScPortSaveError`: `NeverDurable` for storage that can never make a save
  durable, as `FileScPortPersistence` on Windows, which refuses a start at
  revision 24; `Failed` for any other error (#2852).
