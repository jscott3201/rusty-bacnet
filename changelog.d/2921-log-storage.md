---
section: Added
---
- **Rust API:** `bacnet_objects::log_persistence::LogStorage` keeps a log as
  two images and a journal (`FileLogStorage`, `MemoryLogStorage`);
  `snapshot::log::recover` and `snapshot::audit_log::recover` read what a
  start would serve (#2921).
