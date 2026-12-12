---
section: Added
---
- **Rust API:** `LogStorage::close` gives up a log storage's lock for good, whoever else holds the storage. A
  log calls it when it lets go of its storage, and when a start fails after the storage was opened, so the
  files can be opened again through a new storage at once (#2921).
