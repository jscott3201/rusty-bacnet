---
section: Added
---
- **Rust API:** `bacnet_objects::log_persistence::LogStorage`, the storage a log kept as an image and a journal
  will use, with `FileLogStorage` and `MemoryLogStorage`. No log uses it yet: the logs still save through
  `LogPersistence` (#2921).
