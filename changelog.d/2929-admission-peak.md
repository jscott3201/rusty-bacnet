---
section: Added
---
- `RequestAdmissionCounters::confirmed_peak_active` (**Python API:** the
  `confirmed_peak_active` key) reports the most confirmed handlers a server
  had live at once. It replaces the hidden
  `BACnetServer::request_admission_confirmed_peak`; a struct literal of the
  counters needs the new field (#2929).
