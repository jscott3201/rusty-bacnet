---
section: Migration notes
---
- **Audit Reporter write filter (Rust API, #2929):**
  `reports_write_internal(property, priority)` is
  `ObjectAuditPolicy::default().effective(&reporter.configuration())` and then
  `.reports(AuditOperation::WRITE, Some(property), priority)`, with the traits
  `AuditReporterState` and `AuditPolicyResolution` of `bacnet_objects::host`
  imported.
