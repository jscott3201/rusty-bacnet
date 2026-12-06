---
section: Migration notes
---
- **Device audit settings (#2960):** Operations on the Device follow its own
  Auditable_Operations, not the Reporter's. By default that is broader: Device
  writes, DCC, reinitialize, backup and restore are recorded even where the
  Reporter left them out. It is narrower for READ, SUBSCRIPTION and
  NOTIFICATION: to audit reads of the Device, add READ through
  `DeviceObject::set_audit_policy` or Python's
  `configure_audit_recipient(auditable_operations=...)`.
