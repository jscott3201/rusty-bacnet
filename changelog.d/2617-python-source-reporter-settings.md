---
section: Added
---
- **Python API:** `BACnetServer.add_audit_reporter` takes `audit_level`, `auditable_operations` and `issue_confirmed_notifications` for the Reporter a `BACnetNode`'s `source_audit_reporter` names, which needs the first two. Any other Reporter given one is a `ValueError` (#2617).
