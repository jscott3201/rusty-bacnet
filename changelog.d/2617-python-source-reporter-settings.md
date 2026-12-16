---
section: Added
---
- **Python API:** `BACnetServer.add_audit_reporter` takes `audit_level`, `auditable_operations` and `issue_confirmed_notifications` for the Reporter a `BACnetNode`'s `source_audit_reporter` names. `start()` refuses a source without them, and a Reporter that has them with no use (#2617).
