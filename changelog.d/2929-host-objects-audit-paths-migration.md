---
section: Migration notes
---
- **Audit types (Rust API, #2929):** these moved to `bacnet_objects::host`.
  From `audit`: `AuditReporterChangeSink`, `AuditReporterConfiguration`,
  `AuditReporterStatus`, `AuditDeliveryToken`, `AuditLogForwarding`,
  `AuditPolicyAuthority`, `PreparedAuditPolicyWrite`,
  `EffectiveAuditPolicy`, `SelectedAuditReporter`, `TargetAuditAssociation`.
  From `device`: `AuditRecipientChangeSink`, `AuditWriteSource`.
