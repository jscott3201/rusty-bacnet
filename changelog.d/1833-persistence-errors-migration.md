---
section: Migration notes
---
- **Persisted state (Rust API, #1833):** match `Error::Persistence(e)` where a
  snapshot, saved state or a storage backend failed with `Error::Encoding` or
  `OutOfRange`, and read `e.kind()` and `e.is_damage()`. A custom backend
  builds one with `PersistenceError::new(kind, detail)`; its own failure is
  kind `BackendFailed`.
