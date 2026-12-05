---
section: Changed
---
- **Breaking (wire):** an object in NORMAL with nothing to acknowledge no longer
  fails GetEventInformation by naming a missing Notification Class, nor a
  GetEnrollmentSummary whose acknowledgment, event-state, event-type or
  notification-class filter leaves it out (#2920).
