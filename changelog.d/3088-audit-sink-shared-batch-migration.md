---
section: Migration notes
---
- **Audit Log sinks (Rust API, #3088):** a custom `AuditLogNotificationSink` that overrides
  `stage_notification_batch` takes `notifications: Arc<[BACnetAuditNotification]>` instead of a slice; borrow it
  with `&*notifications` where the old body used the slice.
