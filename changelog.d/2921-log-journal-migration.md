---
section: Migration notes
---
- **Durable logs (Rust API, #2921):** replace `FileLogPersistence::new(path)` with
  `FileLogStorage::new(path, LockPolicy::WarnIfUnsupported)`, `with_persistence` with `with_storage` and
  `slot_paths()` with `paths()`; handle `set_commit_cadence`'s `Result`. A backend of your own implements
  `LogStorage` in place of `LogPersistence<R>`: `MemoryLogStorage` is the minimal one to copy, and
  `snapshot::log` and `snapshot::journal` give the octets.
