---
section: Migration notes
---
- **Durable logs (Rust API, #2921):** replace `FileLogPersistence::new(path)` with
  `FileLogStorage::new(path, LockPolicy::WarnIfUnsupported)`, `with_persistence` with `with_storage` and
  `slot_paths()` with `paths()`; handle `set_commit_cadence`'s `Result`. A backend of your own implements
  `LogStorage` in place of `LogPersistence<R>`, and must keep the contract its documentation sets out for a
  call that is refused and one that fails.
