---
section: Migration notes
---
- **Audit Log storage (Rust API, #2921):** replace `AuditLogObject::new(..,
  FileAuditLogPersistence::new(path))` with `AuditLogObject::with_file(..,
  path, LockPolicy::Require)`; a backend of your own implements
  `LogStorage`, not `AuditLogPersistence`, and goes to `new` as an `Arc<dyn
  LogStorage>` with a `LockPolicy`. Pass `LockPolicy::WarnIfUnsupported`
  only where there are no locks and one process opens the storage. Back up
  the slots before the first start: 0.16 refuses them after it.
