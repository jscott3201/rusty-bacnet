---
section: Changed
---
- **Breaking (wire):** an object in NORMAL with nothing to acknowledge that names a
  missing Notification Class no longer fails GetEventInformation, nor a
  GetEnrollmentSummary whose filters leave it out. A GetEnrollmentSummary that
  lists it, as an unfiltered one does, still fails (#2920).
