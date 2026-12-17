---
section: Migration notes
---
- **Log hooks (Rust API, #2929):** `AuditLog::forwarding` is
  `BACnetObject::audit_log_forwarding`, which only the built-in Audit Log
  lends; a wrapper forwards it. `LogBuffer::notification_logger` is gone:
  every log carries the stack's own step, so remove an override of it.
