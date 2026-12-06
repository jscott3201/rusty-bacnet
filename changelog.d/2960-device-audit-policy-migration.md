---
section: Migration notes
---
- **Device audit settings (#2960):** Operations on the Device now follow its
  own Auditable_Operations, by default every operation but READ, NOTIFICATION
  and SUBSCRIPTION, rather than the Reporter's. To keep a narrower selection,
  pass it to `DeviceObject::set_audit_policy` or to
  `configure_audit_recipient(..., auditable_operations=...)`.
