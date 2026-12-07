---
section: Fixed
---
- `ObjectDatabase::retire_refused` ends an object through the code `remove`
  uses, so an Event Enrollment whose evaluator reset fails is recorded for a
  reset as a removed one is; the docs now say where a bare `?` on
  `AdapterRefused` still compiles and when `is_served` starts (#2882).
