---
section: Added
---
- **Rust API:** `ScPortPersistence::save` fails with an `ScPortSaveError`:
  `NeverDurable` for storage that can never make a save durable, such as a
  file system that can't synchronize a directory, which refuses a start at
  revision 24, and `Failed` for any other error (#2852).
