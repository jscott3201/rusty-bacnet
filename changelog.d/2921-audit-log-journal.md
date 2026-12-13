---
section: Changed
---
- **Breaking (Rust API):** the Audit Log keeps its records in two images and a journal on a `LogStorage`,
  answering a change once its sync returns. `AuditLogPersistence` and `FileAuditLogPersistence` are removed;
  `AuditLogObject::new` takes a `LogStorage` and `with_file` a `LockPolicy` (#2921).
