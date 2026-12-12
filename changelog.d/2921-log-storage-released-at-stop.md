---
section: Added
---
- **Rust API:** `DurableWrites::release_storage` and `StorageRelease`: the server's `stop()` has each log
  let go of its storage once its saves have run, so a stopped server's log files can be opened again at
  once, by the same process too (#2921).
