---
section: Added
---
- **Breaking (Rust API):** `RequestAdmissionCounters::confirmed_peak_active` (**Python
  API:** the `confirmed_peak_active` key) reports the most confirmed requests
  a server handled at once. A struct literal of the counters needs the new
  field (#2929).
