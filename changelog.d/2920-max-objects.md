---
section: Changed
---
- `max_objects` in the GetEventInformation, GetAlarmSummary and
  GetEnrollmentSummary budgets (4,096) now limits the objects one request reads,
  not the size of the database. GetEventInformation counts every Notification
  Class too (#2920).
