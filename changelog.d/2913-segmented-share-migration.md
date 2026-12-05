---
section: Migration notes
---
- **Request admission (Rust API, #2913):** `RequestAdmissionPolicy` and
  `RequestAdmissionCounters` stay exhaustive, so a struct literal of either
  needs the new fields; `..RequestAdmissionPolicy::default()` keeps the
  default share of 8.
