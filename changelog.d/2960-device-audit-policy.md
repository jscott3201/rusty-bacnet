---
section: Fixed
---
- **Breaking (wire):** With target auditing the Device serves Audit_Level and
  Auditable_Operations beside its recipient, writable, and they govern
  operations on the Device. Set them with `DeviceObject::set_audit_policy` or,
  in Python, the new `configure_audit_recipient` keywords (#2960).
