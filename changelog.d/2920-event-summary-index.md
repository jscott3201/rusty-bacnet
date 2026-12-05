---
section: Changed
---
- GetEventInformation, GetAlarmSummary and GetEnrollmentSummary read only the objects
  that can be in their answer, through an index the object database keeps, not
  every object: far less work on a large device with few alarms (#2920).
