---
section: Migration notes
---
- **Audit types (Rust API, #2929):** these moved to `bacnet_objects::host`.
  From `audit`: `AuditReporter{ChangeSink,Configuration,Status}`,
  `AuditDeliveryToken`, `AuditLogForwarding`, `OwedForward`, `OwedForwards`,
  `AuditPolicyAuthority`, `PreparedAuditPolicyWrite`, `EffectiveAuditPolicy`,
  `SelectedAuditReporter`, `TargetAuditAssociation`. From `device`:
  `AuditRecipientChangeSink`, `AuditWriteSource`.
