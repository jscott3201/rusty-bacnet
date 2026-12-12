---
section: Added
---
- **Rust API:** `DurableWrites::release_storage`: the server's `stop()` has each object let go of its
  storage once its saves have run, so a stopped server's log files can be opened again at once, by the
  same process too. A stopped log keeps nothing more: build a new one on the files (#2921).
