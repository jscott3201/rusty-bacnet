---
section: Migration notes
---
- **Audit Log storage (Rust API, #2921):** replace `AuditLogObject::new(.., FileAuditLogPersistence::new(path))`
  with `AuditLogObject::with_file(.., path, LockPolicy::Require)`, or pass `Arc<dyn LogStorage>` to `new`; a
  backend of your own implements `LogStorage` in place of `AuditLogPersistence`. Back up the slots before the
  first start: 0.16 refuses them after it. Pass `LockPolicy::WarnIfUnsupported` only where the file system has
  no locks and one process opens the files.
