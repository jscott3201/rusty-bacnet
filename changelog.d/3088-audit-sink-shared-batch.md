---
section: Changed
---
- **Breaking (Rust API):** `AuditLogNotificationSink::stage_notification_batch` takes the batch as a shared
  `Arc<[BACnetAuditNotification]>`, so a sink can keep an unconfirmed batch without copying it (#3088).
