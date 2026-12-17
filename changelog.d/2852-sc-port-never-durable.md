---
section: Changed
---
- **Breaking (Rust API):** `ScPortPersistence::save` returns an
  `ScPortSaveError`: `NeverDurable` for storage that can never make a save
  durable, as `FileScPortPersistence` on a file system that can't
  synchronize a directory, which refuses a start at revision 24; `Failed`
  for any other error (#2852).
