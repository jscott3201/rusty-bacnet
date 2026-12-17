---
section: Migration notes
---
- **Capabilities (Rust API, #2929):** `AuditPolicy`, `StagingSource`,
  `CommandRunner`, `AccessEvents`, `EnrollmentEval`, `CalendarState` and
  `NotificationLogger` moved from `bacnet_objects::traits` to
  `bacnet_objects::host`; update imports. `AuditLog`, `LogBuffer`,
  `FileConfiguration`, `EnrollmentSummaryCapability` and
  `BufferReadyReport` stay where they are, now documented public API.
