---
section: Changed
---
- **Breaking (wire):** an object in NORMAL with nothing to acknowledge no longer
  fails GetEventInformation, or a GetEnrollmentSummary whose filters leave it out,
  by naming a missing Notification Class. It fails them once it is in alarm (#2920).
