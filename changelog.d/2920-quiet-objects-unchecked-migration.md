---
section: Migration notes
---
- **Event summaries (#2920):** a custom `BACnetObject` needs no change; the
  default `event_standing` keeps it read on every request. Override it only if
  the answer follows the object's Event_State and Acked_Transitions after every
  mutable borrow: a wrong `Quiet` or `Silent` hides its alarms. Clients must not
  rely on GetAlarmSummary or GetEnrollmentSummary entry order other than by
  object identifier.
