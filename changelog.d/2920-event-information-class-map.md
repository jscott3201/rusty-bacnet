---
section: Changed
---
- GetEventInformation reads each Notification Class once per request, not once per object it summarizes: on a 4,000-object device with 20 classes a request takes about 0.8 milliseconds instead of 2.0. GetAlarmSummary and GetEnrollmentSummary are unchanged (#2920).
